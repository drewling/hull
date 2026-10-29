#[path = "bootstrap/away.rs"]
mod away;
#[path = "decisions.rs"]
mod decisions;
#[path = "model_picker.rs"]
pub(crate) mod model_picker;
#[path = "new_work.rs"]
pub(crate) mod new_work;
#[path = "bootstrap/portable_project.rs"]
mod portable_project;
#[path = "bootstrap/project_contexts.rs"]
mod project_contexts;
#[path = "project_home.rs"]
mod project_home;
#[path = "bootstrap/provider_connection.rs"]
mod provider_connection;
pub(crate) use away::AwayDataError;
#[path = "routines.rs"]
pub(crate) mod routines;
mod runtime_host;
#[path = "seat_control.rs"]
mod seat_control;
#[cfg(test)]
#[path = "bootstrap/test_support.rs"]
pub(crate) mod test_support;
#[path = "todo.rs"]
pub(crate) mod todo;
#[path = "transcript.rs"]
mod transcript;
#[path = "user_model.rs"]
pub(crate) mod user_model;
#[cfg(target_os = "macos")]
mod voice;
mod wake_consumer;
#[path = "bootstrap/work_start_error.rs"]
mod work_start_error;
pub(crate) use decisions::{AnswerSubmissionError, InboxCountOutcome, ProposalTransitionError};
pub(crate) use portable_project::PortableProjectFolderOutcome;
pub(crate) use project_home::{ProjectHomeLoadOutcome, ProjectHomeTodo};
pub use runtime_host::RuntimeHost;
pub(crate) use seat_control::SeatControlRequest;
pub(crate) use todo::TodoPlanLoadState;
#[cfg(target_os = "macos")]
pub(crate) use voice::VoiceTaskError;

use hull_core::{
    Actor, AttemptId, CommandId, ContentBlock, EventCursor, HeldDeliveryId, Message, MessageId,
    ProjectId, QueueItemId, Role, RunId, Scope, SeatId, SeatView as RuntimeSeatView,
    SeatViewSnapshot, TaskId, ViewAvailability,
};
use hull_runtime::{
    CommandReceipt, ConfiguredRouteSummary, DeliverSeatMessageInput, HostProviderRouteSettings,
    ProjectEventSubscription, ProjectListChangePage, ProjectListEventSubscription, ProjectListPage,
    ProjectListSnapshot, ProviderUsageSnapshot, ProvisionalOutput, Runtime, RuntimeCommand,
    RuntimeError, SeatMessageDelivery, SeatMessageExecution,
};
use hull_runtime::{CreateWorkInput, StoreError};
pub(crate) use project_contexts::ProjectRecoveryIssue;
use project_contexts::{ProjectRuntimeContext, ProjectRuntimeContexts};
use std::{
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
use tokio::{
    runtime::Handle,
    sync::{Notify, broadcast, oneshot},
    task::{JoinError, JoinSet},
};
use work_start_error::WorkStartError;

pub const PROJECT_SEAT_LIMIT: usize = 500;
pub const MAX_ACTIVE_READS: usize = 4;

#[derive(Clone)]
pub(crate) struct WorkStartPlan {
    pub create: CreateWorkInput,
    pub seat_request_id: CommandId,
    pub explicit_seat: Option<SeatId>,
    pub authored_message: Message,
    pub pin_command: CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub generate_command: CommandId,
}

pub(crate) struct StartedRun {
    pub project: ProjectId,
    pub task: TaskId,
    pub owner: SeatId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub tool_activity: Option<hull_runtime::ToolActivitySubscription>,
    pub provisional: broadcast::Receiver<ProvisionalOutput>,
    pub completion: oneshot::Receiver<Result<CommandReceipt, RuntimeError>>,
}

pub(crate) enum SeatMessageResult {
    Started(StartedRun),
    Compacted,
    Held,
}

fn message_blocks(instruction: Option<String>, text: String) -> Vec<ContentBlock> {
    instruction
        .map(|instruction| vec![ContentBlock::Text { text: instruction }])
        .into_iter()
        .flatten()
        .chain(std::iter::once(ContentBlock::Text { text }))
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectSelection {
    project: ProjectId,
    scope: Option<Scope>,
    request_id: CommandId,
}

impl ProjectSelection {
    pub const fn new(project: ProjectId, request_id: CommandId) -> Self {
        Self {
            project,
            scope: None,
            request_id,
        }
    }

    pub const fn new_with_scope(
        project: ProjectId,
        scope: Option<Scope>,
        request_id: CommandId,
    ) -> Self {
        Self {
            project,
            scope,
            request_id,
        }
    }

    pub const fn project(self) -> ProjectId {
        self.project
    }
}

#[derive(Default)]
pub struct ProjectSelectionEpoch {
    current: Option<ProjectSelection>,
}

impl ProjectSelectionEpoch {
    pub fn select(&mut self, project: ProjectId) -> ProjectSelection {
        self.select_with_scope(project, None)
    }

    pub fn select_with_scope(
        &mut self,
        project: ProjectId,
        scope: Option<Scope>,
    ) -> ProjectSelection {
        let selection = ProjectSelection::new_with_scope(project, scope, CommandId::new());
        self.current = Some(selection);
        selection
    }

    pub fn is_current(&self, selection: ProjectSelection) -> bool {
        self.current == Some(selection)
    }
}

#[derive(Clone, Debug)]
pub enum ProjectLoadError {
    Busy,
    Runtime(Arc<RuntimeError>),
    ExecutorStopped,
    TaskFailed(Arc<JoinError>),
}

impl PartialEq for ProjectLoadError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Busy, Self::Busy)
                | (Self::Runtime(_), Self::Runtime(_))
                | (Self::ExecutorStopped, Self::ExecutorStopped)
                | (Self::TaskFailed(_), Self::TaskFailed(_))
        )
    }
}

impl Eq for ProjectLoadError {}

impl std::fmt::Display for ProjectLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => formatter.write_str("project data is busy"),
            Self::Runtime(_) => formatter.write_str("project data operation failed"),
            Self::ExecutorStopped => formatter.write_str("project data executor stopped"),
            Self::TaskFailed(_) => formatter.write_str("project data task failed"),
        }
    }
}

impl std::error::Error for ProjectLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error.as_ref()),
            Self::TaskFailed(error) => Some(error.as_ref()),
            Self::Busy | Self::ExecutorStopped => None,
        }
    }
}

impl From<RuntimeError> for ProjectLoadError {
    fn from(error: RuntimeError) -> Self {
        Self::Runtime(Arc::new(error))
    }
}

pub struct ProjectLoadOutcome {
    pub selection: ProjectSelection,
    pub result: Result<SeatViewSnapshot, ProjectLoadError>,
}

#[allow(
    dead_code,
    reason = "Consumed by the projects-first sidebar integration"
)]
pub struct ProjectListLoadOutcome {
    pub offset: usize,
    pub result: Result<ProjectListPage, ProjectLoadError>,
}

pub struct ProjectListSnapshotLoadOutcome {
    pub offset: usize,
    pub result: Result<ProjectListSnapshot, ProjectLoadError>,
}

#[allow(
    dead_code,
    reason = "Consumed by the projects-first sidebar integration"
)]
#[derive(Debug)]
pub enum ProjectCommandError {
    ExecutorStopped,
    Runtime(RuntimeError),
}

impl std::fmt::Display for ProjectCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExecutorStopped => formatter.write_str("project command executor stopped"),
            Self::Runtime(error) => write!(formatter, "project command failed: {error}"),
        }
    }
}

impl std::error::Error for ProjectCommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error),
            Self::ExecutorStopped => None,
        }
    }
}

struct Reads {
    accepting: bool,
    active: usize,
    foreground: usize,
}

enum ReadAdmission {
    Acquired(ReadGuard),
    Busy,
    Closed,
}

pub(super) struct ReadTracker {
    reads: Mutex<Reads>,
    changed: Notify,
}

impl ReadTracker {
    fn begin(self: &Arc<Self>) -> ReadAdmission {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return ReadAdmission::Closed;
        }
        if reads.foreground >= MAX_ACTIVE_READS {
            return ReadAdmission::Busy;
        }
        reads.active += 1;
        reads.foreground += 1;
        ReadAdmission::Acquired(ReadGuard {
            tracker: self.clone(),
            foreground: true,
        })
    }

    pub(super) fn begin_operation(self: &Arc<Self>) -> Option<ReadGuard> {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reads.accepting {
            return None;
        }
        reads.active += 1;
        Some(ReadGuard {
            tracker: self.clone(),
            foreground: false,
        })
    }

    async fn wait_for_capacity(&self) -> bool {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (accepting, has_capacity) = {
                let reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (reads.accepting, reads.foreground < MAX_ACTIVE_READS)
            };
            if !accepting {
                return false;
            }
            if has_capacity {
                return true;
            }
            changed.await;
        }
    }

    async fn close_and_drain(&self) {
        {
            let mut reads = self
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            reads.accepting = false;
        }
        self.changed.notify_waiters();
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let drained = {
                let reads = self
                    .reads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                reads.active == 0
            };
            if drained {
                return;
            }
            changed.await;
        }
    }
}

pub(super) struct ReadGuard {
    tracker: Arc<ReadTracker>,
    foreground: bool,
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut reads = self
            .tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reads.active -= 1;
        if self.foreground {
            reads.foreground -= 1;
        }
        self.tracker.changed.notify_one();
    }
}

#[cfg(test)]
type EventProjectionBarrier = Arc<Mutex<Option<(mpsc::Sender<()>, Arc<Notify>)>>>;

#[derive(Clone)]
pub struct RuntimeHostData {
    runtime: Runtime,
    project_contexts: Arc<ProjectRuntimeContexts>,
    executor: Handle,
    tracker: Arc<ReadTracker>,
    #[cfg(test)]
    event_page_wait_started: Arc<Mutex<Option<mpsc::Sender<()>>>>,
    #[cfg(test)]
    event_subscribed_cursor: Arc<Mutex<Option<mpsc::Sender<EventCursor>>>>,
    #[cfg(test)]
    fail_next_event_page: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    event_projection_barrier: EventProjectionBarrier,
    #[cfg(test)]
    event_apply_result: Arc<Mutex<Option<mpsc::Sender<bool>>>>,
    route_settings: HostProviderRouteSettings,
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

#[cfg(test)]
impl std::ops::DerefMut for RuntimeProjectData {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.host
    }
}

pub(crate) struct DefaultRoutePresentation {
    pub disabled_reason: Option<String>,
}

struct ResolvedStartRoute {
    route: hull_runtime::RouteId,
    route_source: hull_core::SourceRevision,
    defaults: hull_runtime::ProviderRequestDefaults,
}

fn sign_in_reason(provider_name: &str) -> String {
    format!("Sign in to {provider_name} to start work.")
}

impl RuntimeProjectData {
    #[cfg(test)]
    pub(crate) fn for_test(
        runtime: Runtime,
        executor: Handle,
        project: ProjectId,
        project_name: impl Into<String>,
    ) -> Self {
        Self {
            host: RuntimeHostData {
                project_contexts: Arc::new(ProjectRuntimeContexts::for_test(
                    project,
                    runtime.clone(),
                    HostProviderRouteSettings::default(),
                )),
                runtime,
                executor,
                route_settings: HostProviderRouteSettings::default(),
                #[cfg(test)]
                event_page_wait_started: Arc::new(Mutex::new(None)),
                #[cfg(test)]
                event_subscribed_cursor: Arc::new(Mutex::new(None)),
                #[cfg(test)]
                fail_next_event_page: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                #[cfg(test)]
                event_projection_barrier: Arc::new(Mutex::new(None)),
                #[cfg(test)]
                event_apply_result: Arc::new(Mutex::new(None)),
                tracker: Arc::new(ReadTracker {
                    reads: Mutex::new(Reads {
                        accepting: true,
                        active: 0,
                        foreground: 0,
                    }),
                    changed: Notify::new(),
                }),
            },
            project,
            project_name: project_name.into(),
        }
    }

    pub fn project(&self) -> ProjectId {
        self.project
    }

    pub fn host_data(&self) -> RuntimeHostData {
        self.host.clone()
    }
    pub fn project_name(&self) -> &str {
        &self.project_name
    }

    pub(crate) fn subscribe_project_events(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectEventSubscription, ProjectLoadError> {
        #[cfg(test)]
        if let Some(observer) = self
            .event_subscribed_cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = observer.send(cursor);
        }
        let _guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        self.runtime
            .subscribe_project_events(self.project, cursor)
            .map_err(ProjectLoadError::from)
    }

    #[cfg(test)]
    pub(crate) fn signal_event_page_wait_for_test(&mut self, sender: mpsc::Sender<()>) {
        *self
            .event_page_wait_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn observe_event_subscriptions_for_test(&self, sender: mpsc::Sender<EventCursor>) {
        *self
            .event_subscribed_cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn fail_next_event_page_for_test(&self) {
        self.fail_next_event_page
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn hold_event_projection_for_test(
        &self,
        started: mpsc::Sender<()>,
        release: Arc<Notify>,
    ) {
        *self
            .event_projection_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((started, release));
    }

    #[cfg(test)]
    pub(crate) async fn wait_event_projection_barrier_for_test(&self) {
        let barrier = self
            .event_projection_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((started, release)) = barrier {
            let _ = started.send(());
            release.notified().await;
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_event_apply_for_test(&self, sender: mpsc::Sender<bool>) {
        *self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    #[cfg(test)]
    pub(crate) fn report_event_apply_for_test(&self, applied: bool) {
        if let Some(observer) = self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = observer.send(applied);
        }
    }

    pub(crate) async fn next_project_event_page(
        &self,
        mut subscription: ProjectEventSubscription,
    ) -> Result<(ProjectEventSubscription, hull_runtime::EventPage), ProjectLoadError> {
        #[cfg(test)]
        let fail_next_page = self.fail_next_event_page.clone();
        #[cfg(test)]
        let wait_started = self.event_page_wait_started.clone();
        self.run_on_executor(async move {
            #[cfg(test)]
            if fail_next_page.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(ProjectLoadError::Busy);
            }
            let page = {
                let page_future = subscription.next_page();
                tokio::pin!(page_future);
                #[cfg(test)]
                let mut wait_signal = wait_started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                std::future::poll_fn(|cx| {
                    let result = page_future.as_mut().poll(cx);
                    #[cfg(test)]
                    if result.is_pending()
                        && let Some(sender) = wait_signal.take()
                    {
                        let _ = sender.send(());
                    }
                    result
                })
                .await
                .map_err(ProjectLoadError::from)?
            };
            Ok((subscription, page))
        })
        .await
    }
}

impl RuntimeHostData {
    pub(crate) async fn wait_for_project_event_retry(&self) -> Result<(), ProjectLoadError> {
        self.run_on_executor(async {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            Ok(())
        })
        .await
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
    async fn compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        compact: hull_runtime::commands::CompactCommand,
    ) -> Result<(), String> {
        let ViewAvailability::Available(Some(generation)) = seat.generation else {
            return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
        };
        let route = self.resolve_start_route()?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to compact context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        let compact_input = hull_runtime::CompactContextInput {
            command_id: CommandId::new(),
            project: self.project,
            seat: seat.seat,
            owner: hull_core::OwnerFence::new(seat.seat, generation),
            route: route.route,
            what_to_keep: compact.what_to_keep,
            effort: route.defaults.effort,
            max_output_tokens: route.defaults.max_output_tokens,
            cancellation: tokio_util::sync::CancellationToken::new(),
        };
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.compact_context(compact_input).await
            })
            .await
            .map_err(|_| "The Runtime stopped before compaction could start.".to_owned())?
            .map_err(|error| format!("Conversation compaction failed: {error}"))?;
        Ok(())
    }

    pub(crate) async fn send_seat_message(
        &self,
        seat: RuntimeSeatView,
        text: String,
    ) -> Result<SeatMessageResult, String> {
        self.send_seat_message_with_instruction(seat, text, None)
            .await
    }

    pub(crate) async fn send_routine_intent_to_lead(
        &self,
        text: String,
        requested_seat: Option<SeatId>,
    ) -> Result<(SeatId, SeatMessageResult), String> {
        let project = self.project;
        let context = self.project_runtime_context(project).await?;
        let runtime = context.runtime.clone();
        self.executor
            .spawn(async move { runtime.ensure_default_project_lead(project).await })
            .await
            .map_err(|_| {
                "The Runtime stopped before the project lead could be prepared.".to_owned()
            })?
            .map_err(|_| {
                "The project lead could not be prepared. Keep this draft and retry.".to_owned()
            })?;
        let runtime = context.runtime.clone();
        let designation = self
            .executor
            .spawn(async move { runtime.project_lead_designation(project).await })
            .await
            .map_err(|_| "The Runtime stopped before the project lead could be found.".to_owned())?
            .map_err(|_| {
                "The project's lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        let Some(lead) = designation
            .seat
            .filter(|_| designation.state == hull_runtime::ProjectLeadState::Designated)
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
            .map_err(|_| "The Runtime stopped before the project lead could be loaded.".to_owned())?
            .map_err(|_| {
                "The project lead could not be loaded. Keep this draft and retry.".to_owned()
            })?;
        if !matches!(snapshot.availability, ViewAvailability::Available(())) {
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
        let target_guidance = routine_target_guidance(requested_seat);
        let instruction = format!(
            "The user selected Routine intent. Help them define a routine from their request. {target_guidance} Ask concise follow-up questions when schedule or instruction is unclear. Do not say a routine exists until the routine creation tool confirms it."
        );
        let result = self
            .send_seat_message_with_instruction(seat, text, Some(instruction))
            .await?;
        Ok((lead, result))
    }

    async fn send_seat_message_with_instruction(
        &self,
        seat: RuntimeSeatView,
        text: String,
        instruction: Option<String>,
    ) -> Result<SeatMessageResult, String> {
        let text = text.trim().to_owned();
        if text.is_empty() || seat.project != self.project {
            return Err("Write a message for the selected seat.".to_owned());
        }
        let compact = hull_runtime::commands::parse_compact_command(&text)
            .map_err(|error| error.to_string())?;
        if let Some(compact) = compact {
            self.compact_seat_context(seat, compact).await?;
            return Ok(SeatMessageResult::Compacted);
        }
        if !matches!(&seat.current_task, ViewAvailability::Available(Some(_))) {
            return self.start_seat_work(seat, text, instruction).await;
        }

        let ViewAvailability::Available(Some(task)) = seat.current_task else {
            return Err("This seat has no current task. Try again after it reloads.".to_owned());
        };
        let ViewAvailability::Available(Some(generation)) = seat.generation else {
            return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
        };
        let ViewAvailability::Available(expected_control_revision) = seat.delivery.control_revision
        else {
            return Err("Seat control state is unavailable. Refresh and try again.".to_owned());
        };
        let context = self.project_runtime_context(self.project).await?;
        let route_settings = if self.project_contexts.is_startup_project(self.project) {
            self.route_settings.clone()
        } else {
            context.route_settings
        };
        let route = Self::resolve_start_route_with_settings(&route_settings)?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let task_id = task.id;
        let work = self
            .executor
            .spawn(async move { runtime.work_snapshot(project, task_id, 100).await })
            .await
            .map_err(|_| "The Runtime stopped before the message could be prepared.".to_owned())?
            .map_err(|_| "The seat task could not be loaded. Refresh and try again.".to_owned())?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to send a message.".to_owned()
        })?;
        let run = RunId::new();
        let attempt = AttemptId::new();
        let tool_activity = self.runtime.prepare_tool_activity(run, attempt).ok();
        let provisional = self.runtime.subscribe_provisional();
        let runtime = self.runtime.clone();
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery: HeldDeliveryId::new(),
            project,
            seat: seat.seat,
            expected_generation: Some(generation),
            expected_control_revision,
            message: Message::new(
                MessageId::new(),
                Role::User,
                message_blocks(instruction, text),
            ),
            execution: SeatMessageExecution {
                run,
                attempt,
                task: task_id,
                scope: work.scope,
                route: route.route,
                route_source: route.route_source,
                max_output_tokens: route.defaults.max_output_tokens,
            },
        };
        let delivery = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime.deliver_seat_message(input).await
            })
            .await
            .map_err(|_| "The Runtime stopped before the message was submitted.".to_owned())?
            .map_err(|error| format!("The message could not be sent: {error}"))?;
        let SeatMessageDelivery::Submitted { run, receipt, .. } = delivery else {
            return Ok(SeatMessageResult::Held);
        };
        let (completion_tx, completion) = oneshot::channel();
        let _ = completion_tx.send(Ok(receipt));
        Ok(SeatMessageResult::Started(StartedRun {
            project,
            task: task_id,
            owner: seat.seat,
            run,
            attempt,
            tool_activity,
            provisional,
            completion,
        }))
    }

    async fn start_seat_work(
        &self,
        seat: RuntimeSeatView,
        text: String,
        instruction: Option<String>,
    ) -> Result<SeatMessageResult, String> {
        let task = TaskId::new();
        let scope = Scope::new(self.project, None, None)
            .map_err(|_| "The project scope could not be prepared for this seat.".to_owned())?;
        let authored_message = Message::new(
            MessageId::new(),
            Role::User,
            message_blocks(instruction, text.clone()),
        );
        self.start_work_with_progress(
            WorkStartPlan {
                create: CreateWorkInput {
                    command_id: CommandId::new(),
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
                    first_obligation: QueueItemId::new(),
                    owner: seat.seat,
                    source_revision: None,
                },
                seat_request_id: CommandId::new(),
                explicit_seat: Some(seat.seat),
                authored_message,
                pin_command: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                generate_command: CommandId::new(),
            },
            None,
        )
        .await
        .map_err(|error| {
            error.report(self.project);
            error.to_string()
        })
        .map(SeatMessageResult::Started)
    }

    pub(crate) async fn discover_commands(
        &self,
    ) -> Result<hull_runtime::commands::CommandRegistry, String> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err("Runtime is busy. Try searching again.".to_owned()),
            ReadAdmission::Closed => {
                return Err("Runtime stopped. Reopen the project and try again.".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        let user_root = std::env::var_os("HOME").map(PathBuf::from);
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .command_registry(project, user_root.as_deref())
                    .await
                    .map_err(|_| {
                        "Commands could not be loaded. Reopen the project and try again.".to_owned()
                    })
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn expand_prompt_command(
        &self,
        original_message: &str,
    ) -> Result<hull_runtime::commands::ExpandedCommand, String> {
        use hull_runtime::commands::CommandKind;

        let registry = self.discover_commands().await?;
        let invocation = registry
            .parse(original_message)
            .map_err(|error| match error {
                hull_runtime::commands::CommandError::NotFound => {
                    "That command is not available. Check its name and project command files."
                        .to_owned()
                }
                _ => {
                    "Command arguments could not be read. Check the quoting and required arguments."
                        .to_owned()
                }
            })?
            .ok_or_else(|| "Start the message with a slash command.".to_owned())?;
        if invocation.entry.kind == CommandKind::BuiltIn {
            return Err(format!(
                "`/{}` is an app operation and cannot be used as a work prompt.",
                invocation.entry.name
            ));
        }
        registry
            .expand(&invocation, registry.project_root())
            .map_err(|_| {
                "The command could not be loaded. Check its file and any referenced project files, then try again.".to_owned()
            })
    }

    pub(crate) fn default_route_presentation(&self) -> DefaultRoutePresentation {
        let settings = self.current_route_settings();
        match settings.and_then(|settings| Self::resolve_default_route_with_settings(&settings)) {
            Ok(route) => DefaultRoutePresentation {
                disabled_reason: (!route.has_credential_metadata)
                    .then(|| sign_in_reason(route.provider_name)),
            },
            Err(reason) => DefaultRoutePresentation {
                disabled_reason: Some(reason),
            },
        }
    }

    /// Returns a project-scoped view sharing the same Runtime and read/shutdown tracker.
    #[must_use]
    #[allow(
        dead_code,
        reason = "Consumed by the projects-first sidebar integration"
    )]
    pub fn for_project(&self, project: ProjectId, project_name: impl Into<String>) -> Self {
        self.host.for_project(project, project_name)
    }

    async fn project_runtime_context(
        &self,
        project: ProjectId,
    ) -> Result<ProjectRuntimeContext, String> {
        let contexts = self.project_contexts.clone();
        self.executor
            .spawn(async move { contexts.ensure(project).await })
            .await
            .map_err(|_| "The Runtime stopped before opening the project context.".to_owned())?
    }

    pub(crate) async fn latest_project_undo_file_count(
        &self,
        seat: SeatId,
    ) -> Result<Option<usize>, String> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return Err("Runtime is busy. Try again when it is ready.".into());
            }
            ReadAdmission::Closed => {
                return Err("Runtime stopped. Reopen the project and try again.".into());
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .latest_project_undo_file_count(project, seat)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn undo_latest_project_turn(
        &self,
        seat: SeatId,
    ) -> Result<hull_runtime::ProjectUndoResult, String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Runtime stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .undo_latest_project_turn(project, seat, PathBuf::new())
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
    }

    pub async fn load_project(&self, selection: ProjectSelection) -> ProjectLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return ProjectLoadOutcome {
                    selection,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return ProjectLoadOutcome {
                    selection,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let base_runtime = self.runtime.clone();
        let contexts = self.project_contexts.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let runtime = match contexts.ensure(project).await {
                Ok(context) => {
                    // Runtime's existing recovery lease serializes concurrent recovery and
                    // returns immediately when ready. Never provision around an unresolved gate.
                    runtime_host::reconcile_selected_project(
                        &context.runtime,
                        &contexts,
                        project,
                    )
                    .await;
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
        });
        let result = task
            .await
            .map_err(map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        ProjectLoadOutcome { selection, result }
    }
}

impl RuntimeHostData {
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

    #[allow(
        dead_code,
        reason = "Consumed by the projects-first sidebar integration"
    )]
    pub async fn load_projects(&self, offset: usize, limit: usize) -> ProjectListLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return ProjectListLoadOutcome {
                    offset,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return ProjectListLoadOutcome {
                    offset,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            runtime.list_projects(offset, limit).await
        });
        let result = task
            .await
            .map_err(map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        ProjectListLoadOutcome { offset, result }
    }

    pub async fn load_project_list_snapshot(
        &self,
        offset: usize,
        limit: usize,
    ) -> ProjectListSnapshotLoadOutcome {
        let started = std::time::Instant::now();
        tracing::info!(offset, limit, "project list snapshot admission requested");
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                tracing::info!(offset, limit, "project list snapshot admission busy");
                return ProjectListSnapshotLoadOutcome {
                    offset,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                tracing::info!(offset, limit, "project list snapshot admission closed");
                return ProjectListSnapshotLoadOutcome {
                    offset,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        tracing::info!(offset, limit, "project list snapshot admitted");
        let runtime = self.runtime.clone();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let runtime_started = std::time::Instant::now();
            tracing::info!(offset, limit, "project list runtime query started");
            runtime
                .project_list_snapshot(offset, limit)
                .await
                .inspect(|_| {
                    tracing::info!(
                        offset,
                        limit,
                        elapsed_ms = runtime_started.elapsed().as_millis(),
                        "project list runtime query resolved"
                    );
                })
                .inspect_err(|_| {
                    tracing::info!(
                        offset,
                        limit,
                        elapsed_ms = runtime_started.elapsed().as_millis(),
                        "project list runtime query failed"
                    );
                })
        });
        let result = task
            .await
            .map_err(map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        tracing::info!(
            offset,
            limit,
            elapsed_ms = started.elapsed().as_millis(),
            succeeded = result.is_ok(),
            "project list snapshot load completed"
        );
        ProjectListSnapshotLoadOutcome { offset, result }
    }

    pub(crate) fn subscribe_project_list_events(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectListEventSubscription, ProjectLoadError> {
        let _guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        self.runtime
            .subscribe_project_list_events(cursor)
            .map_err(ProjectLoadError::from)
    }

    pub(crate) async fn next_project_list_event_page(
        &self,
        mut subscription: ProjectListEventSubscription,
    ) -> Result<(ProjectListEventSubscription, ProjectListChangePage), ProjectLoadError> {
        self.run_on_executor(async move {
            let page = subscription
                .next_page()
                .await
                .map_err(ProjectLoadError::from)?;
            Ok((subscription, page))
        })
        .await
    }

    pub(crate) async fn project_list_changes_after(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectListChangePage, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            runtime
                .project_list_changes_after(cursor)
                .await
                .map_err(ProjectLoadError::from)
        })
        .await
    }

    pub(crate) async fn project_list_changes_through(
        &self,
        cursor: EventCursor,
        high_water: EventCursor,
    ) -> Result<ProjectListChangePage, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            runtime
                .project_list_changes_through(cursor, high_water)
                .await
                .map_err(ProjectLoadError::from)
        })
        .await
    }

    #[allow(
        dead_code,
        reason = "Consumed by the connected-provider sidebar surface"
    )]
    pub async fn provider_usage_snapshot(
        &self,
    ) -> Result<Vec<ProviderUsageSnapshot>, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.provider_usage_snapshot()
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    #[allow(
        dead_code,
        reason = "Consumed by the projects-first sidebar integration"
    )]
    pub async fn submit_project_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommandReceipt, ProjectCommandError> {
        if !matches!(
            command,
            RuntimeCommand::CreateProject { .. }
                | RuntimeCommand::RenameProject { .. }
                | RuntimeCommand::ArchiveProject { .. }
                | RuntimeCommand::ReorderProject { .. }
        ) {
            return Err(ProjectCommandError::Runtime(
                RuntimeError::InvalidProjectCommand,
            ));
        }
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.submit(command).await })
            .await
            .map_err(|_| ProjectCommandError::ExecutorStopped)?
            .map_err(ProjectCommandError::Runtime)
    }
}

impl RuntimeProjectData {
    #[cfg(test)]
    async fn start_work(&self, plan: WorkStartPlan) -> Result<StartedRun, WorkStartError> {
        self.start_work_with_progress(plan, None).await
    }

    async fn start_work_with_progress(
        &self,
        plan: WorkStartPlan,
        seat_ready: Option<oneshot::Sender<()>>,
    ) -> Result<StartedRun, WorkStartError> {
        if plan.create.scope.project() != self.project || plan.authored_message.content().is_empty()
        {
            return Err(WorkStartError::safe(
                "validate_request",
                "The work request is invalid. Review it and try again.",
            ));
        }
        let project = self.project;
        let context = self.project_runtime_context(project).await.map_err(|_| {
            WorkStartError::safe(
                "resolve_project",
                "The project runtime is unavailable. Reopen the project and try again.",
            )
        })?;
        let route_settings = self
            .current_route_settings()
            .map_err(|message| WorkStartError::safe("resolve_route", message))?;
        let resolved = Self::resolve_start_route_with_settings(&route_settings)
            .map_err(|message| WorkStartError::safe("resolve_route", message))?;
        let runtime = context.runtime;
        let ensure_seat = hull_runtime::EnsureNativeSeatForStart {
            request_id: plan.seat_request_id,
            project,
            candidate_seat: plan.create.owner,
            explicitly_selected_seat: plan.explicit_seat,
        };
        let runtime_for_seat = runtime.clone();
        let seat = WorkStartError::execute(
            &self.executor,
            "prepare_seat",
            "A seat could not be prepared for this work. Retry the same request.",
            "The Runtime stopped before checking project seats. Retry the same request.",
            async move {
                runtime_for_seat
                    .ensure_native_seat_for_start(ensure_seat)
                    .await
            },
        )
        .await?
        .seat;
        if let Some(seat_ready) = seat_ready {
            let _ = seat_ready.send(());
        }
        let mut dispatch_plan = plan;
        dispatch_plan.create.owner = seat;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            WorkStartError::safe(
                "admit_start",
                "The Runtime is shutting down. Reopen the project to retry.",
            )
        })?;
        self.persist_start_work(&runtime, &dispatch_plan).await?;
        self.dispatch_start_run(
            runtime,
            dispatch_plan,
            resolved.route,
            resolved.route_source,
            resolved.defaults,
            guard,
        )
        .await
    }

    fn resolve_default_route_with_settings(
        settings: &HostProviderRouteSettings,
    ) -> Result<ConfiguredRouteSummary, String> {
        let route = settings
            .default_route
            .as_ref()
            .ok_or_else(|| "No default provider route is configured.".to_owned())?;
        settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .cloned()
            .ok_or_else(|| {
                "The default provider route is not available. Check provider settings.".to_owned()
            })
    }

    fn current_route_settings(&self) -> Result<HostProviderRouteSettings, String> {
        if self.project_contexts.data_dir().is_none() {
            return Ok(self.route_settings.clone());
        }
        let active = self
            .runtime
            .active_host_provider_route_settings()
            .map_err(|_| "Provider settings could not be refreshed. Try again.".to_owned())?;
        #[cfg(test)]
        if active
            .as_ref()
            .is_some_and(|settings| settings.default_route.is_none())
            && self.route_settings.default_route.is_some()
        {
            return Ok(self.route_settings.clone());
        }
        Ok(active.unwrap_or_else(|| self.route_settings.clone()))
    }

    fn resolve_start_route(&self) -> Result<ResolvedStartRoute, String> {
        let settings = self.current_route_settings()?;
        Self::resolve_start_route_with_settings(&settings)
    }

    fn resolve_start_route_with_settings(
        settings: &HostProviderRouteSettings,
    ) -> Result<ResolvedStartRoute, String> {
        let route = settings
            .default_route
            .as_ref()
            .ok_or_else(|| "No default provider route is configured.".to_owned())?;
        let summary = settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .ok_or_else(|| {
                "The default provider route is not available. Check provider settings.".to_owned()
            })?;
        if !summary.has_credential_metadata {
            return Err(sign_in_reason(summary.provider_name));
        }
        let route = summary.id.clone();
        let route_source = settings
            .route_source
            .clone()
            .ok_or_else(|| "The provider route source is unavailable.".to_owned())?;
        let defaults = settings
            .request_defaults
            .iter()
            .find(|(configured, _)| *configured == route)
            .map(|(_, defaults)| *defaults)
            .unwrap_or_default();
        Ok(ResolvedStartRoute {
            route,
            route_source,
            defaults,
        })
    }

    async fn persist_start_work(
        &self,
        runtime: &Runtime,
        plan: &WorkStartPlan,
    ) -> Result<(), WorkStartError> {
        let project = self.project;
        let create = plan.create.clone();
        let task = plan.create.task;
        let runtime_for_snapshot = runtime.clone();
        let snapshot = WorkStartError::execute(
            &self.executor,
            "check_seats",
            "Project seats could not be checked. Try again.",
            "Project seats could not be checked. Try again.",
            async move {
                runtime_for_snapshot
                    .seat_view_snapshot(project, PROJECT_SEAT_LIMIT)
                    .await
            },
        )
        .await?;
        if !hull_runtime::eligible_seat_ids(&snapshot).contains(&create.owner) {
            return Err(WorkStartError::safe(
                "check_seats",
                "That seat is no longer available. Choose another seat and retry.",
            ));
        }
        let runtime_for_create = runtime.clone();
        let receipt = WorkStartError::execute(
            &self.executor,
            "save_work",
            "The work could not be saved. Retry to check the same request.",
            "The Runtime stopped before saving this work.",
            async move {
                runtime_for_create
                    .submit(RuntimeCommand::CreateWork { input: create })
                    .await
            },
        )
        .await?;
        if receipt.task != Some(plan.create.task) {
            return Err(WorkStartError::safe(
                "confirm_work",
                "The saved work could not be confirmed. Retry the same request.",
            ));
        }

        let runtime_for_work = runtime.clone();
        let work = WorkStartError::execute(
            &self.executor,
            "load_saved_work",
            "The saved work could not be prepared for a run.",
            "The saved work could not be prepared for a run.",
            async move { runtime_for_work.work_snapshot(project, task, 100).await },
        )
        .await?;
        if work.execution_input.is_none() {
            let runtime_for_artifact = runtime.clone();
            let authored_message = plan.authored_message.clone();
            let artifact = WorkStartError::execute(
                &self.executor,
                "save_authored_input",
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
            let pin_command = plan.pin_command;
            WorkStartError::execute(
                &self.executor,
                "attach_authored_input",
                "The authored request could not be attached to this work.",
                "The authored request could not be attached to this work.",
                async move {
                    runtime_for_pin
                        .submit(RuntimeCommand::SetWorkExecutionInput {
                            command_id: pin_command,
                            project,
                            task,
                            actor: Actor::User,
                            expected_revision: 0,
                            input: artifact,
                        })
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
        route: hull_runtime::RouteId,
        route_source: hull_core::SourceRevision,
        defaults: hull_runtime::ProviderRequestDefaults,
        guard: ReadGuard,
    ) -> Result<StartedRun, WorkStartError> {
        let mut admitted = runtime.subscribe_run_admitted();
        let provisional = runtime.subscribe_provisional();
        let project = self.project;
        let task = plan.create.task;
        let owner = plan.create.owner;
        let run = plan.run;
        let attempt = plan.attempt;
        let tool_activity = runtime.prepare_tool_activity(run, attempt).ok();
        let message = plan.authored_message.clone();
        let (completion_tx, mut completion) = oneshot::channel();
        let generate = RuntimeCommand::Generate {
            command_id: plan.generate_command,
            run,
            attempt,
            task,
            scope: plan.create.scope,
            owner,
            route,
            route_source,
            messages: vec![message],
            max_output_tokens: defaults.max_output_tokens,
            effort: defaults.effort,
        };
        self.executor.spawn(async move {
            let _guard = guard;
            let result = runtime.submit(generate).await;
            let _ = completion_tx.send(result);
        });
        loop {
            tokio::select! {
                event = admitted.recv() => match event {
                    Ok(event) if event.project == project && event.task == task && event.run == run && event.attempt == attempt && event.owner == owner => {
                        return Ok(StartedRun { project, task, owner, run, attempt, tool_activity, provisional, completion });
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                    Err(broadcast::error::RecvError::Closed) => return Err(WorkStartError::safe(
                        "observe_run",
                        "The run could not be observed after dispatch.",
                    )),
                },
                result = &mut completion => {
                    let result = match result {
                        Ok(result) => result,
                        Err(error) => return Err(WorkStartError::completion_channel(
                            "confirm_run",
                            "The Runtime stopped before the run could be confirmed.",
                            error,
                        )),
                    };
                    let receipt_confirms_run = result
                        .as_ref()
                        .is_ok_and(|receipt| receipt.task == Some(task));
                    if receipt_confirms_run || has_matching_admission(&mut admitted, project, task, run, attempt, owner) {
                        let (completion_tx, completion) = oneshot::channel();
                        let _ = completion_tx.send(result);
                        return Ok(StartedRun { project, task, owner, run, attempt, tool_activity, provisional, completion });
                    }
                    match result {
                        Err(error) => return Err(WorkStartError::runtime(
                            "start_run",
                            "The work was saved, but the provider run did not start. Retry the same work.",
                            error,
                        )),
                        Ok(_) => return Err(WorkStartError::safe(
                            "confirm_run",
                            "The run could not be confirmed for this work. Reload the seat and check its transcript.",
                        )),
                    }
                }
            }
        }
    }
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

fn has_matching_admission(
    receiver: &mut broadcast::Receiver<hull_runtime::RunAdmitted>,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
) -> bool {
    loop {
        match receiver.try_recv() {
            Ok(event)
                if event.project == project
                    && event.task == task
                    && event.run == run
                    && event.attempt == attempt
                    && event.owner == owner =>
            {
                return true;
            }
            Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                return false;
            }
        }
    }
}

fn map_join_error(error: JoinError) -> ProjectLoadError {
    ProjectLoadError::TaskFailed(Arc::new(error))
}

#[cfg(test)]
#[path = "bootstrap/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bootstrap/app_tool_flow.rs"]
mod app_tool_flow;
