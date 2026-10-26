#[path = "decisions.rs"]
mod decisions;
#[path = "new_work.rs"]
pub(crate) mod new_work;
#[path = "project_home.rs"]
mod project_home;
#[path = "routines.rs"]
pub(crate) mod routines;
#[path = "seat_control.rs"]
mod seat_control;
#[path = "todo.rs"]
pub(crate) mod todo;
#[path = "transcript.rs"]
mod transcript;
#[path = "user_model.rs"]
pub(crate) mod user_model;
pub(crate) use decisions::{AnswerSubmissionError, InboxCountOutcome, ProposalTransitionError};
pub(crate) use project_home::{ProjectHomeLoadOutcome, ProjectHomeTodo};
pub(crate) use seat_control::SeatControlRequest;
pub(crate) use todo::TodoPlanLoadState;

use hull_core::{
    Actor, AttemptId, CommandId, ContentBlock, EventCursor, HeldDeliveryId, Message, MessageId,
    ProjectId, QueueItemId, Role, RunId, Scope, SeatId, SeatView as RuntimeSeatView,
    SeatViewSnapshot, TaskId, ViewAvailability,
};
use hull_runtime::{
    CommandReceipt, ConfiguredRouteSummary, DeliverSeatMessageInput, HostProviderRouteSettings,
    ProjectEventSubscription, ProjectListPage, ProviderUsageSnapshot, ProvisionalOutput, Runtime,
    RuntimeCommand, RuntimeError, SeatMessageDelivery, SeatMessageExecution, ShutdownMode,
    open_host_runtime,
};
use hull_runtime::{CreateWorkInput, StoreError};
use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    thread,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, broadcast, oneshot},
    task::{JoinError, JoinSet},
};
use uuid::Uuid;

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
    pub provisional: broadcast::Receiver<ProvisionalOutput>,
    pub completion: oneshot::Receiver<Result<CommandReceipt, RuntimeError>>,
}

pub(crate) enum SeatMessageResult {
    Started(StartedRun),
    Held,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectSelection {
    project: ProjectId,
    request_id: CommandId,
}

impl ProjectSelection {
    pub const fn new(project: ProjectId, request_id: CommandId) -> Self {
        Self {
            project,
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
        let selection = ProjectSelection::new(project, CommandId::new());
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

struct ReadTracker {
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

    fn begin_operation(self: &Arc<Self>) -> Option<ReadGuard> {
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

struct ReadGuard {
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
pub struct RuntimeProjectData {
    runtime: Runtime,
    executor: Handle,
    tracker: Arc<ReadTracker>,
    #[cfg(test)]
    event_page_wait_started: Arc<Mutex<Option<mpsc::Sender<()>>>>,
    #[cfg(test)]
    event_subscribed_cursor: Arc<Mutex<Option<mpsc::Sender<EventCursor>>>>,
    #[cfg(test)]
    disconnect_after_applied_page: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    event_projection_barrier: EventProjectionBarrier,
    #[cfg(test)]
    event_apply_result: Arc<Mutex<Option<mpsc::Sender<bool>>>>,
    route_settings: HostProviderRouteSettings,
    project: ProjectId,
    project_name: String,
}

pub(crate) struct DefaultRoutePresentation {
    pub model: Option<String>,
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
            runtime,
            executor,
            route_settings: HostProviderRouteSettings::default(),
            #[cfg(test)]
            event_page_wait_started: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            event_subscribed_cursor: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            disconnect_after_applied_page: Arc::new(std::sync::atomic::AtomicBool::new(false)),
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
            project,
            project_name: project_name.into(),
        }
    }

    pub fn project(&self) -> ProjectId {
        self.project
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
    pub(crate) fn disconnect_after_applied_page_for_test(&self) {
        self.disconnect_after_applied_page
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn take_disconnect_after_applied_page_for_test(&self) -> bool {
        self.disconnect_after_applied_page
            .swap(false, std::sync::atomic::Ordering::SeqCst)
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
        let wait_started = self.event_page_wait_started.clone();
        self.run_on_executor(async move {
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

    pub(crate) async fn send_seat_message(
        &self,
        seat: RuntimeSeatView,
        text: String,
    ) -> Result<SeatMessageResult, String> {
        let text = text.trim().to_owned();
        if text.is_empty() || seat.project != self.project {
            return Err("Write a message for the selected seat.".to_owned());
        }
        if !matches!(&seat.current_task, ViewAvailability::Available(Some(_))) {
            return self.start_seat_work(seat, text).await;
        }

        let ViewAvailability::Available(Some(task)) = seat.current_task else {
            return Err("This seat has no current task. Try again after it reloads.".to_owned());
        };
        let ViewAvailability::Available(generation) = seat.generation else {
            return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
        };
        let ViewAvailability::Available(expected_control_revision) = seat.delivery.control_revision
        else {
            return Err("Seat control state is unavailable. Refresh and try again.".to_owned());
        };
        let route = self.resolve_start_route()?;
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
        let provisional = self.runtime.subscribe_provisional();
        let runtime = self.runtime.clone();
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery: HeldDeliveryId::new(),
            project,
            seat: seat.seat,
            expected_generation: generation,
            expected_control_revision,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text }],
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
            provisional,
            completion,
        }))
    }

    async fn start_seat_work(
        &self,
        seat: RuntimeSeatView,
        text: String,
    ) -> Result<SeatMessageResult, String> {
        self.resolve_start_route()?;
        let task = TaskId::new();
        let scope = Scope::new(self.project, None, None)
            .map_err(|_| "The project scope could not be prepared for this seat.".to_owned())?;
        let authored_message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: text.clone() }],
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
        match self.resolve_default_route() {
            Ok(route) => DefaultRoutePresentation {
                model: Some(route.model.clone()),
                disabled_reason: (!route.has_credential_metadata)
                    .then(|| sign_in_reason(route.provider_name)),
            },
            Err(reason) => DefaultRoutePresentation {
                model: None,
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
        Self {
            runtime: self.runtime.clone(),
            executor: self.executor.clone(),
            tracker: self.tracker.clone(),
            #[cfg(test)]
            event_page_wait_started: self.event_page_wait_started.clone(),
            #[cfg(test)]
            event_subscribed_cursor: self.event_subscribed_cursor.clone(),
            #[cfg(test)]
            disconnect_after_applied_page: self.disconnect_after_applied_page.clone(),
            #[cfg(test)]
            event_projection_barrier: self.event_projection_barrier.clone(),
            #[cfg(test)]
            event_apply_result: self.event_apply_result.clone(),
            route_settings: self.route_settings.clone(),
            project,
            project_name: project_name.into(),
        }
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
        let runtime = self.runtime.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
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

    #[cfg(test)]
    pub(crate) async fn start_work(&self, plan: WorkStartPlan) -> Result<StartedRun, String> {
        self.start_work_with_progress(plan, None).await
    }

    pub(crate) async fn start_work_with_progress(
        &self,
        plan: WorkStartPlan,
        seat_ready: Option<oneshot::Sender<()>>,
    ) -> Result<StartedRun, String> {
        if plan.create.scope.project() != self.project || plan.authored_message.content().is_empty()
        {
            return Err("The work request is invalid. Review it and try again.".to_owned());
        }
        let resolved = self.resolve_start_route()?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let ensure_seat = hull_runtime::EnsureNativeSeatForStart {
            request_id: plan.seat_request_id,
            project,
            candidate_seat: plan.create.owner,
            explicitly_selected_seat: plan.explicit_seat,
        };
        let seat = self
            .executor
            .spawn(async move { runtime.ensure_native_seat_for_start(ensure_seat).await })
            .await
            .map_err(|_| {
                "The Runtime stopped before checking project seats. Retry the same request."
                    .to_owned()
            })?
            .map_err(|error| format!("A seat could not be prepared for this work: {error}"))?
            .seat;
        if let Some(seat_ready) = seat_ready {
            let _ = seat_ready.send(());
        }
        let mut dispatch_plan = plan;
        dispatch_plan.create.owner = seat;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to retry.".to_owned()
        })?;
        self.persist_start_work(&dispatch_plan).await?;
        self.dispatch_start_run(
            dispatch_plan,
            resolved.route,
            resolved.route_source,
            resolved.defaults,
            guard,
        )
        .await
    }

    fn resolve_default_route(&self) -> Result<&ConfiguredRouteSummary, String> {
        let route = self
            .route_settings
            .default_route
            .as_ref()
            .ok_or_else(|| "No default provider route is configured.".to_owned())?;
        self.route_settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .ok_or_else(|| {
                "The default provider route is not available. Check provider settings.".to_owned()
            })
    }

    fn resolve_start_route(&self) -> Result<ResolvedStartRoute, String> {
        let summary = self.resolve_default_route()?;
        if !summary.has_credential_metadata {
            return Err(sign_in_reason(summary.provider_name));
        }
        let route = summary.id.clone();
        let route_source = self
            .route_settings
            .route_source
            .clone()
            .ok_or_else(|| "The provider route source is unavailable.".to_owned())?;
        let defaults = self
            .route_settings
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

    async fn persist_start_work(&self, plan: &WorkStartPlan) -> Result<(), String> {
        let runtime = self.runtime.clone();
        let project = self.project;
        let create = plan.create.clone();
        let snapshot = self
            .executor
            .spawn(async move {
                runtime
                    .seat_view_snapshot(project, PROJECT_SEAT_LIMIT)
                    .await
            })
            .await
            .map_err(|_| "Project seats could not be checked. Try again.".to_owned())?
            .map_err(|_| "Project seats could not be checked. Try again.".to_owned())?;
        if !hull_runtime::eligible_seat_ids(&snapshot).contains(&create.owner) {
            return Err("That seat is no longer available. Choose another seat and retry.".into());
        }
        let runtime = self.runtime.clone();
        let receipt = self
            .executor
            .spawn(async move {
                runtime
                    .submit(RuntimeCommand::CreateWork { input: create })
                    .await
            })
            .await
            .map_err(|_| "The Runtime stopped before saving this work.".to_owned())?
            .map_err(|_| {
                "The work could not be saved. Retry to check the same request.".to_owned()
            })?;
        if receipt.task != Some(plan.create.task) {
            return Err("The saved work could not be confirmed. Retry the same request.".into());
        }

        let runtime = self.runtime.clone();
        let project = self.project;
        let task = plan.create.task;
        let work = self
            .executor
            .spawn(async move { runtime.work_snapshot(project, task, 100).await })
            .await
            .map_err(|_| "The saved work could not be prepared for a run.".to_owned())?
            .map_err(|_| "The saved work could not be prepared for a run.".to_owned())?;
        if work.execution_input.is_none() {
            let runtime = self.runtime.clone();
            let authored_message = plan.authored_message.clone();
            let artifact = self
                .executor
                .spawn(async move {
                    runtime
                        .write_work_execution_input_artifact(project, task, vec![authored_message])
                        .await
                })
                .await
                .map_err(|_| "The authored request could not be saved for the run.".to_owned())?
                .map_err(|_| "The authored request could not be saved for the run.".to_owned())?;
            let runtime = self.runtime.clone();
            let pin_command = plan.pin_command;
            self.executor
                .spawn(async move {
                    runtime
                        .submit(RuntimeCommand::SetWorkExecutionInput {
                            command_id: pin_command,
                            project,
                            task,
                            actor: Actor::User,
                            expected_revision: 0,
                            input: artifact,
                        })
                        .await
                })
                .await
                .map_err(|_| "The authored request could not be attached to this work.".to_owned())?
                .map_err(|_| {
                    "The authored request could not be attached to this work.".to_owned()
                })?;
        }
        Ok(())
    }

    async fn dispatch_start_run(
        &self,
        plan: WorkStartPlan,
        route: hull_runtime::RouteId,
        route_source: hull_core::SourceRevision,
        defaults: hull_runtime::ProviderRequestDefaults,
        guard: ReadGuard,
    ) -> Result<StartedRun, String> {
        let mut admitted = self.runtime.subscribe_run_admitted();
        let provisional = self.runtime.subscribe_provisional();
        let runtime = self.runtime.clone();
        let project = self.project;
        let task = plan.create.task;
        let owner = plan.create.owner;
        let run = plan.run;
        let attempt = plan.attempt;
        let message = plan.authored_message.clone();
        let (completion_tx, mut completion) = oneshot::channel();
        let generate = RuntimeCommand::Generate {
            command_id: plan.generate_command,
            run,
            attempt,
            task,
            scope: plan.create.scope.clone(),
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
                        return Ok(StartedRun { project, task, owner, run, attempt, provisional, completion });
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {},
                    Err(broadcast::error::RecvError::Closed) => return Err("The run could not be observed after dispatch.".into()),
                },
                result = &mut completion => {
                    let Ok(result) = result else {
                        return Err("The Runtime stopped before the run could be confirmed.".into());
                    };
                    let receipt_confirms_run = result
                        .as_ref()
                        .is_ok_and(|receipt| receipt.task == Some(task));
                    if receipt_confirms_run || has_matching_admission(&mut admitted, project, task, run, attempt, owner) {
                        let (completion_tx, completion) = oneshot::channel();
                        let _ = completion_tx.send(result);
                        return Ok(StartedRun { project, task, owner, run, attempt, provisional, completion });
                    }
                    if result.is_ok() {
                        return Err("The run could not be confirmed for this work. Reload the seat and check its transcript.".into());
                    }
                    return Err("The work was saved, but the provider run did not start. Retry the same work.".into());
                }
            }
        }
    }

    pub async fn wait_for_read_capacity(&self) -> bool {
        self.tracker.wait_for_capacity().await
    }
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

pub struct RuntimeHost {
    data: RuntimeProjectData,
    root: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    driver: Option<thread::JoinHandle<()>>,
}

static SHARED_RUNTIME_HOST: OnceLock<Mutex<Weak<RuntimeHost>>> = OnceLock::new();

impl RuntimeHost {
    pub fn shared() -> Result<Arc<Self>, String> {
        Self::shared_at(app_data_dir()?)
    }

    pub fn shared_at(root: PathBuf) -> Result<Arc<Self>, String> {
        let shared = SHARED_RUNTIME_HOST.get_or_init(|| Mutex::new(Weak::new()));
        let mut shared_host = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(host) = shared_host.upgrade() {
            return if host.root == root {
                Ok(host)
            } else {
                Err("Runtime is already initialized with a different data directory".to_owned())
            };
        }
        let host = Arc::new(Self::start_at(root)?);
        *shared_host = Arc::downgrade(&host);
        Ok(host)
    }

    fn start_at(root: PathBuf) -> Result<Self, String> {
        let host_root = root.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel();
        let driver = thread::Builder::new()
            .name("hull-runtime".to_owned())
            .spawn(move || {
                let Ok(tokio) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .thread_name("hull-tokio")
                    .build()
                else {
                    let _ = ready_tx.send(Err("Runtime executor could not start".to_owned()));
                    return;
                };
                let (runtime, route_settings, project, project_name) =
                    match initialize_runtime(&tokio, &root) {
                        Ok(initialized) => initialized,
                        Err(error) => {
                            let _ = ready_tx.send(Err(error));
                            return;
                        }
                    };
                let tracker = Arc::new(ReadTracker {
                    reads: Mutex::new(Reads {
                        accepting: true,
                        active: 0,
                        foreground: 0,
                    }),
                    changed: Notify::new(),
                });
                let data = RuntimeProjectData {
                    runtime: runtime.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
                    #[cfg(test)]
                    event_page_wait_started: Arc::new(Mutex::new(None)),
                    #[cfg(test)]
                    event_subscribed_cursor: Arc::new(Mutex::new(None)),
                    #[cfg(test)]
                    disconnect_after_applied_page: Arc::new(std::sync::atomic::AtomicBool::new(
                        false,
                    )),
                    #[cfg(test)]
                    event_projection_barrier: Arc::new(Mutex::new(None)),
                    #[cfg(test)]
                    event_apply_result: Arc::new(Mutex::new(None)),
                    route_settings,
                    project,
                    project_name,
                };
                if ready_tx.send(Ok(data)).is_err() {
                    let _ = tokio.block_on(runtime.shutdown(ShutdownMode::Drain));
                    return;
                }
                tokio.block_on(async move {
                    let _ = stop_rx.await;
                    tracker.close_and_drain().await;
                    let _ = runtime.shutdown(ShutdownMode::Drain).await;
                });
            })
            .map_err(|_| "Runtime driver thread could not start".to_owned())?;
        let data = ready_rx
            .recv()
            .map_err(|_| "Runtime driver stopped during startup".to_owned())??;
        Ok(Self {
            data,
            root: host_root,
            stop: Some(stop_tx),
            driver: Some(driver),
        })
    }

    pub fn data(&self) -> RuntimeProjectData {
        self.data.clone()
    }

    #[cfg(test)]
    fn shutdown_and_join(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(driver) = self.driver.take() {
            let _ = driver.join();
        }
    }
}

impl Drop for RuntimeHost {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(driver) = self.driver.take() {
            let _ = thread::Builder::new()
                .name("hull-runtime-reaper".to_owned())
                .spawn(move || {
                    let _ = driver.join();
                });
        }
    }
}

fn initialize_runtime(
    tokio: &tokio::runtime::Runtime,
    root: &Path,
) -> Result<(Runtime, HostProviderRouteSettings, ProjectId, String), String> {
    fs::create_dir_all(root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let project = load_or_create_project_id(root)?;
    let project_root =
        std::env::current_dir().map_err(|_| "Project directory is unavailable".to_owned())?;
    let opened = tokio
        .block_on(open_host_runtime(root, project, &project_root))
        .map_err(|error| {
            match error {
                hull_runtime::OpenHostRuntimeError::Store(_) => "Hull database could not be opened",
                hull_runtime::OpenHostRuntimeError::ProviderConfig(_) => {
                    "Provider route configuration could not be loaded"
                }
                hull_runtime::OpenHostRuntimeError::McpConfig(_) => {
                    "Project MCP configuration could not be loaded"
                }
                hull_runtime::OpenHostRuntimeError::ProjectRoot(_) => {
                    "Project directory could not be opened"
                }
                hull_runtime::OpenHostRuntimeError::Runtime(
                    hull_runtime::RuntimeError::McpSetup,
                ) => "A configured project MCP server could not connect",
                hull_runtime::OpenHostRuntimeError::Runtime(_) => "Hull Runtime could not start",
            }
            .to_owned()
        })?;
    let runtime = opened.runtime;
    let route_settings = opened.route_settings;
    let project_name = tokio
        .block_on(async {
            match runtime.project_roster(project, 1).await {
                Ok(roster) => Ok(roster.project.name),
                Err(RuntimeError::Store(StoreError::ProjectNotFound)) => {
                    let name = root
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or("Hull")
                        .to_owned();
                    runtime
                        .submit(RuntimeCommand::CreateProject {
                            command_id: CommandId::new(),
                            project,
                            name: name.clone(),
                            root: None,
                        })
                        .await
                        .map(|_| name)
                }
                Err(error) => Err(error),
            }
        })
        .map_err(|_| "Hull workspace could not be loaded".to_owned())?;
    tokio
        .block_on(async { runtime.start_routine_scheduler() })
        .map_err(|_| "Hull routine scheduler could not start".to_owned())?;
    Ok((runtime, route_settings, project, project_name))
}

fn app_data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        let home =
            std::env::var_os("HOME").ok_or_else(|| "Home directory is unavailable".to_owned())?;
        Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(data).join("hull"));
        }
        let home =
            std::env::var_os("HOME").ok_or_else(|| "Home directory is unavailable".to_owned())?;
        Ok(PathBuf::from(home).join(".local/share/hull"))
    }
}

fn load_or_create_project_id(root: &Path) -> Result<ProjectId, String> {
    let path = root.join("project-id");
    match fs::read_to_string(&path) {
        Ok(value) => Uuid::parse_str(value.trim())
            .map(ProjectId::from_uuid)
            .map_err(|_| "Saved workspace identity is invalid".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let project = ProjectId::new();
            fs::write(path, project.as_uuid().to_string())
                .map_err(|_| "Workspace identity could not be saved".to_owned())?;
            Ok(project)
        }
        Err(_) => Err("Saved workspace identity could not be read".to_owned()),
    }
}

#[cfg(test)]
#[path = "bootstrap/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bootstrap/app_tool_flow.rs"]
mod app_tool_flow;
