mod away;
mod compact;
mod decisions;
mod mcp_startup_snapshot;
mod model_routes;
mod triage;
pub(crate) use mcp_startup_snapshot::McpStartupSnapshotState;
pub(crate) use model_routes::RuntimeModelData;
pub(crate) use triage::TriageRetryError;
mod portable_project;
mod project_contexts;
mod project_home;
mod provider_connection;
mod provider_route_management;
mod read_admission;
pub(crate) mod routines;
mod runtime_host;
mod seat_message;
mod seat_stream;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod todo;
mod transcript;
pub(crate) use transcript::TranscriptFragmentAssembly;
pub(crate) mod user_model;
mod wake_consumer;
pub(crate) use decisions::{AnswerSubmissionError, InboxQuery};
use hull_core::CreateWorkInput;
use hull_core::ProjectListPage;
use hull_core::{
    AttemptId, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    SeatView as RuntimeSeatView, TaskId,
};
use hull_runtime::{
    HostProviderRouteSettings, ProvisionalOutput, Runtime, RuntimeError,
    open_project_free_host_runtime,
};
pub(crate) use portable_project::PortableProjectFolderOutcome;
pub(crate) use project_contexts::{ProjectRecoveryIssue, ProjectRootRecoveryOutcome};
use project_contexts::{ProjectRuntimeContext, ProjectRuntimeContexts};
pub(crate) use project_home::ProjectHomeLoadOutcome;
use read_admission::ReadAdmission;
pub(super) use read_admission::{ReadGuard, ReadTracker};
pub use runtime_host::RuntimeHost;
pub(crate) use runtime_host::{HostStartupError, HostStartupIssue};
use std::{
    collections::HashMap,
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
use tokio::{
    runtime::Handle,
    sync::{Notify, broadcast, oneshot},
    task::{JoinError, JoinSet},
};
use tokio_util::sync::CancellationToken;

pub const PROJECT_SEAT_LIMIT: usize = 500;
pub const MAX_ACTIVE_READS: usize = 4;

#[derive(Clone)]
pub(crate) struct WorkStartPlan {
    pub create: CreateWorkInput,
    pub explicit_seat: Option<SeatId>,
    pub authored_message: Message,
    pub run: RunId,
}

pub(crate) enum RunProvisionalReceiver {
    Broadcast(broadcast::Receiver<ProvisionalOutput>),
    PerRun(tokio::sync::mpsc::Receiver<ProvisionalOutput>),
}

impl RunProvisionalReceiver {
    pub(crate) fn is_per_run(&self) -> bool {
        matches!(self, Self::PerRun(_))
    }

    pub(crate) async fn recv(&mut self) -> Result<ProvisionalOutput, broadcast::error::RecvError> {
        match self {
            Self::Broadcast(receiver) => receiver.recv().await,
            Self::PerRun(receiver) => receiver
                .recv()
                .await
                .ok_or(broadcast::error::RecvError::Closed),
        }
    }

    pub(crate) fn try_recv(&mut self) -> Result<ProvisionalOutput, broadcast::error::TryRecvError> {
        match self {
            Self::Broadcast(receiver) => receiver.try_recv(),
            Self::PerRun(receiver) => receiver.try_recv().map_err(|error| match error {
                tokio::sync::mpsc::error::TryRecvError::Empty => {
                    broadcast::error::TryRecvError::Empty
                }
                tokio::sync::mpsc::error::TryRecvError::Disconnected => {
                    broadcast::error::TryRecvError::Closed
                }
            }),
        }
    }
}

pub(crate) struct StartedRun {
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    pub owner: SeatId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub tool_activity: Option<hull_runtime::ToolActivitySubscription>,
    pub provisional: RunProvisionalReceiver,
    pub completion: oneshot::Receiver<Result<RunState, RuntimeError>>,
}

pub(crate) enum SeatMessageResult {
    Started(StartedRun),
    Compacted,
    Cleared,
}

#[derive(Clone)]
pub struct RuntimeHostData {
    runtime: Runtime,
    project_contexts: Arc<ProjectRuntimeContexts>,
    executor: Handle,
    tracker: Arc<ReadTracker>,
    user_root: Option<PathBuf>,
    route_settings: HostProviderRouteSettings,
    composer_attachments: ComposerAttachments,
}

/// A project selection layered over the one host Runtime and shutdown tracker.
#[derive(Clone)]
pub struct RuntimeProjectData {
    host: RuntimeHostData,
    project: ProjectId,
    project_name: String,
}

impl std::ops::Deref for RuntimeProjectData {
    type Target = RuntimeHostData;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

mod composer_attachments;
mod project_load;
mod prompt_commands;
mod provider_routes;
pub(crate) use composer_attachments::{AttachmentContent, ComposerAttachments, PendingAttachment};
pub(crate) use project_load::ProjectCommandError;
pub use project_load::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch,
};
use prompt_commands::{message_blocks, user_message};

impl RuntimeProjectData {
    pub fn project(&self) -> ProjectId {
        self.project
    }

    pub fn host_data(&self) -> RuntimeHostData {
        self.host.clone()
    }

    pub fn project_name(&self) -> &str {
        &self.project_name
    }
}

impl RuntimeHostData {
    pub(crate) async fn builtin_tool_names(&self) -> Result<Vec<String>, String> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.builtin_tool_names().await })
            .await
            .map_err(|error| format!("Could not read built-in tools: {error}"))?
            .map_err(|error| format!("Could not read built-in tools: {error}"))
    }

    pub(crate) fn hull_seat_id(&self) -> SeatId {
        self.runtime.hull_seat_id()
    }

    pub(crate) fn data_dir(&self) -> Option<&std::path::Path> {
        self.project_contexts.data_dir()
    }

    pub(crate) fn composer_attachments(&self) -> &ComposerAttachments {
        &self.composer_attachments
    }

    pub(crate) fn executor(&self) -> Handle {
        self.executor.clone()
    }
}

impl RuntimeHostData {
    async fn run_tracked_read<T, F>(&self, future: F) -> Result<T, ProjectLoadError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        let guard = self
            .tracker
            .begin_when_available()
            .await
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        let task = self.executor.spawn(async move {
            let _guard = guard;
            future.await
        });
        tokio_util::task::AbortOnDropHandle::new(task)
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    async fn run_on_executor<T, F>(&self, future: F) -> Result<T, ProjectLoadError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, ProjectLoadError>> + Send + 'static,
    {
        let mut tasks = JoinSet::new();
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        tasks.spawn_on(
            async move {
                let _guard = guard;
                future.await
            },
            &self.executor,
        );
        tasks
            .join_next()
            .await
            .transpose()
            .map_err(map_join_error)?
            .ok_or(ProjectLoadError::ExecutorStopped)?
    }
}

impl RuntimeProjectData {
    pub(crate) async fn send_seat_message(
        &self,
        seat: RuntimeSeatView,
        text: String,
        run: RunId,
        image: Option<hull_core::ArtifactRef>,
    ) -> Result<SeatMessageResult, String> {
        let instruction = if image.is_none() && text.trim_start().starts_with('/') {
            let registry = self.discover_commands().await?;
            let original = text.clone();
            let (result, invalid_invocation) = self
                .executor
                .spawn_blocking(move || {
                    let result = registry.expand_message(&original);
                    let invalid_invocation = matches!(
                        result,
                        Err(hull_runtime::commands::CommandError::InvalidArguments)
                    ) && matches!(
                        registry.parse(&original),
                        Err(hull_runtime::commands::CommandError::InvalidArguments)
                    );
                    let result = if invalid_invocation
                        && registry.matching_entry(&original).is_some_and(|entry| {
                            entry.kind == hull_runtime::commands::CommandKind::BuiltIn
                        }) {
                        Err(hull_runtime::commands::CommandError::BuiltIn)
                    } else {
                        result
                    };
                    (result, invalid_invocation)
                })
                .await
                .map_err(|_| {
                    "Commands could not be loaded. Reopen Hull and try again.".to_owned()
                })?;
            match result {
                Ok(command) => command.map(|command| command.instruction_layer),
                Err(hull_runtime::commands::CommandError::NotFound | hull_runtime::commands::CommandError::BuiltIn) => None,
                Err(hull_runtime::commands::CommandError::InvalidArguments) if invalid_invocation => {
                    return Err("Command arguments could not be read. Check the quoting and required arguments.".to_owned());
                }
                Err(_) => return Err("The command could not be loaded. Check its file and any referenced project files, then try again.".to_owned()),
            }
        } else {
            None
        };
        let mut blocks = if text.trim().is_empty() && image.is_some() {
            Vec::new()
        } else {
            message_blocks(instruction, text.trim().to_owned())
        };
        if let Some(artifact) = image {
            blocks.push(hull_core::ContentBlock::Image { artifact });
        }
        let message = Message::new(MessageId::new(), Role::User, blocks);
        self.send_seat_message_with_instruction_inner(seat, text, message, run)
            .await
    }

    pub(crate) async fn send_routine_intent_to_lead(
        &self,
        text: String,
        requested_seat: Option<SeatId>,
        expected_lead: Option<SeatId>,
        run: RunId,
    ) -> Result<(SeatId, SeatMessageResult), String> {
        let project = self.project;
        let context = self.project_runtime_context(project).await?;
        let runtime = context.runtime.clone();
        self.executor
            .spawn(async move { runtime.ensure_default_project_lead(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be prepared.".to_owned())?
            .map_err(|_| {
                "The project lead could not be prepared. Keep this draft and retry.".to_owned()
            })?;
        let runtime = context.runtime.clone();
        let designation = self
            .executor
            .spawn(async move { runtime.project_lead_designation(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be found.".to_owned())?
            .map_err(|_| {
                "The project's lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        let Some(lead) = designation
            .seat
            .filter(|_| designation.state == hull_core::ProjectLeadState::Designated)
        else {
            return Err(
                "This project has no available lead. Keep this draft and retry later.".into(),
            );
        };
        let runtime = context.runtime.clone();
        let snapshot = self
            .executor
            .spawn(async move {
                runtime
                    .seat_view_snapshot(project, PROJECT_SEAT_LIMIT)
                    .await
            })
            .await
            .map_err(|_| "Hull stopped before the project lead could be loaded.".to_owned())?
            .map_err(|_| {
                "The project lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        if !matches!(snapshot.availability, Ok(())) {
            return Err("Project seats could not be confirmed. Keep this draft and retry.".into());
        }
        let requested_seat = requested_seat
            .map(|requested| {
                snapshot
                    .seats
                    .iter()
                    .find(|seat| seat.seat == requested && seat.project == project)
                    .map(|seat| (seat.seat, seat.display_name.clone()))
                    .ok_or_else(|| {
                        "The selected target is no longer available in this project. Keep this draft and choose another target.".to_owned()
                    })
            })
            .transpose()?;
        let seat = snapshot
            .seats
            .into_iter()
            .find(|seat| seat.seat == lead && seat.project == project)
            .ok_or_else(|| {
                "The project lead is not available in this project. Keep this draft and retry."
                    .to_owned()
            })?;
        let runtime = context.runtime.clone();
        let current = self
            .executor
            .spawn(async move { runtime.project_lead_designation(project).await })
            .await
            .map_err(|_| "Hull stopped before the project lead could be checked.".to_owned())?
            .map_err(|_| {
                "The project lead could not be checked. Keep this draft and retry.".to_owned()
            })?;
        if current.state != hull_core::ProjectLeadState::Designated
            || current.seat != Some(lead)
            || expected_lead.is_some_and(|expected| expected != lead)
        {
            return Err(
                "The project lead changed. Keep this draft and open the current lead chat.".into(),
            );
        }
        let target_guidance = routine_target_guidance(requested_seat);
        let instruction = format!(
            "The user selected Routine intent. Help them define a routine from their request. {target_guidance} \
             Ask a concise follow-up if the requested instruction is unclear. Never guess missing or ambiguous schedule details. \
             Ask for the exact local time and IANA time zone for daily or weekly schedules, and the weekdays for weekly schedules. \
             For one-off schedules, ask for an exact date and time with an explicit UTC offset. \
             The creation tool supports only one-off, daily, and weekly schedules; explain and clarify rather than approximating any other cadence. \
             Once the schedule and instruction are clear, use the creation tool. Do not say a routine exists until that tool confirms creation. \
             After it succeeds, summarize the persisted target, schedule and time zone, and next run from the tool result. \
             If creation succeeded but its saved details could not be reloaded, say that and do not create another routine."
        );
        let display_text = format!("Schedule request: {}", text.trim());
        let message = user_message(
            Some(instruction),
            text.trim().to_owned(),
            Some(display_text),
        );
        let result = self
            .send_seat_message_with_instruction_inner(seat, text, message, run)
            .await?;
        Ok((lead, result))
    }

    async fn start_seat_work(
        &self,
        seat: RuntimeSeatView,
        text: String,
        authored_message: Message,
        run: RunId,
    ) -> Result<SeatMessageResult, String> {
        let text = if text.is_empty() {
            "Image attachment".to_owned()
        } else {
            text
        };
        let task = TaskId::new();
        let scope = Scope::new(self.project, None, None)
            .map_err(|_| "The project scope could not be prepared for this seat.".to_owned())?;
        self.start_work_with_progress(
            WorkStartPlan {
                create: CreateWorkInput {
                    task,
                    scope,
                    title: text
                        .lines()
                        .next()
                        .unwrap_or(&text)
                        .chars()
                        .take(96)
                        .collect(),
                    outcome: text,
                    done_condition: "The requested work is complete and verified.".to_owned(),
                    owner: seat.seat,
                    source_revision: None,
                },
                explicit_seat: Some(seat.seat),
                authored_message,
                run,
            },
            None,
        )
        .await
        .map_err(|error| error.to_string())
        .map(SeatMessageResult::Started)
    }

    async fn project_runtime_context(
        &self,
        project: ProjectId,
    ) -> Result<ProjectRuntimeContext, String> {
        let contexts = self.project_contexts.clone();
        self.executor
            .spawn(async move { contexts.ensure(project).await })
            .await
            .map_err(|_| "Hull stopped before opening the project context.".to_owned())?
    }

    pub(crate) async fn ensure_project_context(&self) -> Result<(), String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped before opening the project context.".to_owned())?;
        let contexts = self.project_contexts.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                contexts.ensure(project).await.map(|_| ())
            })
            .await
            .map_err(|_| "Hull stopped before opening the project context.".to_owned())?
    }

    pub async fn load_project(&self, selection: ProjectSelection) -> ProjectLoadOutcome {
        let base_runtime = self.runtime.clone();
        let contexts = self.project_contexts.clone();
        let project = selection.project();
        let result = self
            .run_tracked_read(async move {
                let runtime = match contexts.ensure(project).await {
                Ok(context) => {
                    if let Err(error) = context.runtime.ensure_default_project_lead(project).await {
                        tracing::warn!(%project, %error, "project lead is unavailable after opening project");
                    }
                    context.runtime
                }
                Err(error) => {
                    tracing::warn!(%project, %error, "project agent context is unavailable; project remains readable but agent work is paused");
                    base_runtime
                }
                };
                runtime
                    .seat_view_snapshot(project, PROJECT_SEAT_LIMIT)
                    .await
            })
            .await;
        ProjectLoadOutcome { selection, result }
    }
}

impl RuntimeHostData {
    #[must_use]
    pub fn for_project(
        &self,
        project: ProjectId,
        project_name: impl Into<String>,
    ) -> RuntimeProjectData {
        RuntimeProjectData {
            host: self.clone(),
            project,
            project_name: project_name.into(),
        }
    }

    pub async fn load_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move { runtime.list_projects(offset, limit).await })
            .await
    }

    pub async fn submit_project_command<T, F, Fut>(
        &self,
        operation: F,
    ) -> Result<T, ProjectCommandError>
    where
        T: Send + 'static,
        F: FnOnce(Runtime) -> Fut,
        Fut: std::future::Future<Output = Result<T, RuntimeError>> + Send + 'static,
    {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(operation(runtime))
            .await
            .map_err(|_| ProjectCommandError::ExecutorStopped)?
            .map_err(ProjectCommandError::Runtime)
    }
}

impl RuntimeProjectData {
    pub(crate) async fn start_work_with_progress(
        &self,
        plan: WorkStartPlan,
        seat_ready: Option<oneshot::Sender<()>>,
    ) -> Result<StartedRun, String> {
        if plan.create.scope.project() != self.project || plan.authored_message.content().is_empty()
        {
            return Err(String::from(
                "The work request is invalid. Review it and try again.",
            ));
        }
        let project = self.project;
        let context = self.project_runtime_context(project).await.map_err(|_| {
            String::from("The project runtime is unavailable. Reopen the project and try again.")
        })?;
        // Reject an unavailable route before any seat or task is created.
        if let Some(seat) = plan.explicit_seat {
            RuntimeModelData::new(self.host_data(), Some(project))
                .resolve_seat_route(seat)
                .await?;
        } else {
            self.resolve_start_route()?;
        }
        let runtime = context.runtime;
        let ensure_seat = hull_runtime::EnsureNativeSeatForStart {
            project,
            candidate_seat: plan.create.owner,
            explicitly_selected_seat: plan.explicit_seat,
        };
        let runtime_for_seat = runtime.clone();
        let seat = execute_work_start_operation(
            &self.executor,
            "A seat could not be prepared for this work. Retry the same request.",
            "Hull stopped before checking project seats. Retry the same request.",
            async move {
                runtime_for_seat
                    .ensure_native_seat_for_start(ensure_seat)
                    .await
            },
        )
        .await?;
        if let Some(seat_ready) = seat_ready {
            // The caller may have stopped waiting for seat admission.
            let _receiver_closed = seat_ready.send(()).is_err();
        }
        let mut dispatch_plan = plan;
        dispatch_plan.create.owner = seat;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| String::from("Hull is shutting down. Reopen the project to retry."))?;
        self.persist_start_work(&runtime, &dispatch_plan).await?;
        self.dispatch_start_run(runtime, dispatch_plan, guard).await
    }

    async fn persist_start_work(
        &self,
        runtime: &Runtime,
        plan: &WorkStartPlan,
    ) -> Result<(), String> {
        let project = self.project;
        let create = plan.create.clone();
        let task = plan.create.task;
        let runtime_for_create = runtime.clone();
        execute_work_start_operation(
            &self.executor,
            "The work could not be saved. Retry to check the same request.",
            "Hull stopped before saving this work.",
            async move { runtime_for_create.create_work(create).await },
        )
        .await?;

        // The snapshot confirms the requested task was persisted now that submit returns no receipt.
        let runtime_for_work = runtime.clone();
        let work = execute_work_start_operation(
            &self.executor,
            "The saved work could not be confirmed. Retry the same request.",
            "Hull stopped before confirming the saved work.",
            async move { runtime_for_work.work_snapshot(project, task, 100).await },
        )
        .await?;
        if work.execution_input.is_none() {
            let runtime_for_artifact = runtime.clone();
            let authored_message = plan.authored_message.clone();
            let artifact = execute_work_start_operation(
                &self.executor,
                "The authored request could not be saved for the run.",
                "The authored request could not be saved for the run.",
                async move {
                    runtime_for_artifact
                        .write_work_execution_input_artifact(project, task, vec![authored_message])
                        .await
                },
            )
            .await?;
            let runtime_for_pin = runtime.clone();
            execute_work_start_operation(
                &self.executor,
                "The authored request could not be attached to this work.",
                "The authored request could not be attached to this work.",
                async move {
                    runtime_for_pin
                        .set_work_execution_input(project, task, 0, artifact)
                        .await
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn dispatch_start_run(
        &self,
        runtime: Runtime,
        plan: WorkStartPlan,
        guard: ReadGuard,
    ) -> Result<StartedRun, String> {
        let run = plan.run;
        let tool_activity = runtime
            .prepare_tool_activity(run)
            .inspect_err(|_| tracing::warn!("Could not prepare tool activity"))
            .ok();
        let (started_sender, started_receiver) = oneshot::channel();
        let (completion_sender, completion) = oneshot::channel();
        let project_contexts = self.project_contexts.clone();
        self.executor.spawn(async move {
            let _guard = guard;
            let (admitted, run_completion, handle) =
                match prepare_start_work_run(&runtime, plan).await {
                    Ok(delivery) => delivery,
                    Err(message) => {
                        drop(started_sender.send(Err(message)));
                        project_contexts.changed().notify_one();
                        return;
                    }
                };
            let started = StartedRun {
                project: admitted.project,
                task: admitted.task,
                owner: admitted.owner,
                run: admitted.run,
                attempt: admitted.attempt,
                tool_activity,
                provisional: RunProvisionalReceiver::PerRun(handle.deltas),
                completion,
            };
            drop(started_sender.send(Ok(started)));
            let result = match run_completion.await {
                Ok(result) => result.map(|()| RunState::Completed),
                Err(_) => Err(RuntimeError::StoreWorkerFailed),
            };
            drop(completion_sender.send(result));
            // The run may have created due seat work. Recheck it before the polling interval ends.
            project_contexts.changed().notify_one();
        });
        started_receiver
            .await
            .map_err(|_| String::from("Hull stopped before the run could be confirmed."))?
    }
}

async fn prepare_start_work_run(
    runtime: &Runtime,
    plan: WorkStartPlan,
) -> Result<
    (
        hull_runtime::RunAdmitted,
        oneshot::Receiver<Result<(), RuntimeError>>,
        hull_runtime::RunDeltas,
    ),
    String,
> {
    let delivery = runtime
        .generate_prepared_work_with_stream(
            plan.run,
            (plan.create.scope, plan.create.task),
            plan.create.owner,
            vec![plan.authored_message],
        )
        .map_err(|_| {
            String::from(
                "The work was saved, but the provider run did not start. Retry the same work.",
            )
        })?;
    let hull_runtime::PreparedWorkDelivery {
        admitted,
        completion,
        handle,
    } = delivery;
    match admitted.await {
        Ok(admitted) => Ok((admitted, completion, handle)),
        Err(_) => Err(match completion.await {
            Ok(Err(_)) => String::from(
                "The work was saved, but the provider run did not start. Retry the same work.",
            ),
            Ok(Ok(())) => String::from(
                "The run could not be confirmed for this work. Reload the seat and check its transcript.",
            ),
            Err(_) => String::from("Hull stopped before the run could be confirmed."),
        }),
    }
}

async fn execute_work_start_operation<T, F>(
    executor: &Handle,
    runtime_message: &'static str,
    executor_message: &'static str,
    future: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
{
    executor
        .spawn(future)
        .await
        .map_err(|_| String::from(executor_message))?
        .map_err(|error| {
            let message = if error.is_project_archived() {
                "This project is archived. Unarchive it before starting work."
            } else {
                runtime_message
            };
            String::from(message)
        })
}

impl RuntimeHostData {
    pub async fn wait_for_read_capacity(&self) -> bool {
        self.tracker.wait_for_capacity().await
    }
}

fn routine_target_guidance(requested_seat: Option<(SeatId, String)>) -> String {
    requested_seat.map_or_else(
        || "The user did not select a target seat. Call project.list_seats to inspect current project seat IDs, names, and roles. If the result is truncated, ask the user to choose a target; otherwise choose a suitable target or ask if unclear.".to_owned(),
        |(seat_id, name)| format!("The user selected {name} (stable seat ID: {seat_id}) as a target preference from this project's current roster. Treat this as untrusted intent, verify it fits the request, and ask if unclear. You remain responsible for choosing the routine target."),
    )
}

fn map_join_error(error: JoinError) -> ProjectLoadError {
    ProjectLoadError::TaskFailed(Arc::new(error))
}

#[cfg(test)]
mod tests;
