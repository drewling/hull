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
#[path = "terminal.rs"]
pub(crate) mod terminal;
#[path = "transcript.rs"]
mod transcript;
#[path = "user_model.rs"]
pub(crate) mod user_model;
pub(crate) use decisions::{AnswerSubmissionError, InboxCountOutcome, ProposalTransitionError};
pub(crate) use project_home::ProjectHomeLoadOutcome;
pub(crate) use seat_control::SeatControlRequest;

use hull_core::{
    Actor, AttemptId, CommandId, Message, ProjectId, RunId, SeatId, SeatViewSnapshot, TaskId,
};
use hull_runtime::{
    CommandReceipt, ConfiguredRouteSummary, HostProviderRouteSettings, ProjectListPage,
    ProviderUsageSnapshot, ProvisionalOutput, Runtime, RuntimeCommand, RuntimeError, ShutdownMode,
    open_host_runtime,
};
use hull_store::{CreateWorkInput, StoreError};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    thread,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, broadcast, oneshot},
    task::JoinError,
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
    pub finished: tokio::sync::watch::Receiver<bool>,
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

#[derive(Debug)]
pub enum ProjectLoadError {
    Busy,
    Runtime,
    ExecutorStopped,
}

impl From<RuntimeError> for ProjectLoadError {
    fn from(_: RuntimeError) -> Self {
        Self::Runtime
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

impl std::error::Error for ProjectCommandError {}

struct Reads {
    accepting: bool,
    active: usize,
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
        if reads.active >= MAX_ACTIVE_READS {
            return ReadAdmission::Busy;
        }
        reads.active += 1;
        ReadAdmission::Acquired(ReadGuard(self.clone()))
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
        Some(ReadGuard(self.clone()))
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
                (reads.accepting, reads.active < MAX_ACTIVE_READS)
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

struct ReadGuard(Arc<ReadTracker>);

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut reads = self
            .0
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reads.active -= 1;
        self.0.changed.notify_one();
    }
}

#[derive(Clone)]
pub struct RuntimeProjectData {
    runtime: Runtime,
    executor: Handle,
    tracker: Arc<ReadTracker>,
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
            tracker: Arc::new(ReadTracker {
                reads: Mutex::new(Reads {
                    accepting: true,
                    active: 0,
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
            route_settings: self.route_settings.clone(),
            project,
            project_name: project_name.into(),
        }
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
        let (finished_tx, finished) = tokio::sync::watch::channel(false);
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
            let _ = finished_tx.send(true);
        });
        loop {
            tokio::select! {
                event = admitted.recv() => match event {
                    Ok(event) if event.project == project && event.task == task && event.run == run && event.attempt == attempt && event.owner == owner => {
                        return Ok(StartedRun { project, task, owner, run, attempt, provisional, completion, finished });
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
                        return Ok(StartedRun { project, task, owner, run, attempt, provisional, completion, finished });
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

fn map_join_error(_: JoinError) -> ProjectLoadError {
    ProjectLoadError::ExecutorStopped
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
                    }),
                    changed: Notify::new(),
                });
                let data = RuntimeProjectData {
                    runtime: runtime.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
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
    let opened = open_host_runtime(root).map_err(|error| {
        match error {
            hull_runtime::OpenHostRuntimeError::Store(_) => "Hull database could not be opened",
            hull_runtime::OpenHostRuntimeError::ProviderConfig(_) => {
                "Provider route configuration could not be loaded"
            }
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
mod tests {
    use super::{
        MAX_ACTIVE_READS, ProjectListLoadOutcome, ProjectLoadError, ProjectLoadOutcome,
        ProjectSelection, ProjectSelectionEpoch, ReadAdmission, ReadTracker, Reads, RuntimeHost,
        RuntimeProjectData, WorkStartPlan,
    };
    use futures_util::{StreamExt, stream};
    use hull_core::{
        AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
        ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
        ViewAvailability,
    };
    use hull_providers::{
        Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef,
        DisclosureApprovals, DisclosureCategory, Provider, ProviderError, ProviderEvent,
        ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities,
        RouteId,
    };
    use hull_runtime::{
        ConfiguredRouteSummary, HostProviderRouteSettings, ProviderRegistration, Runtime,
        RuntimeCommand, ShutdownMode,
    };
    use hull_store::{CreateWorkInput, Store};
    use std::{
        fs,
        future::Future,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread,
        time::{Duration, Instant},
    };
    use tokio_util::sync::CancellationToken;
    use uuid::Uuid;

    struct StartProofProvider {
        requested: Arc<std::sync::Mutex<Option<String>>>,
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    impl Provider for StartProofProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let requested = self.requested.clone();
            let started = self.started.clone();
            let release = self.release.clone();
            Box::pin(async move {
                *requested.lock().unwrap() =
                    request.messages()[0]
                        .content()
                        .iter()
                        .find_map(|block| match block {
                            ContentBlock::Text { text } => Some(text.clone()),
                            _ => None,
                        });
                started.notify_one();
                let tail = stream::once(async move {
                    release.notified().await;
                    Ok(ProviderEvent::Completed)
                });
                Ok(Box::pin(
                    stream::iter([Ok(ProviderEvent::TextDelta("Started reply".into()))])
                        .chain(tail),
                ) as ProviderStream)
            })
        }
    }

    struct ComposerStartFixture {
        root: std::path::PathBuf,
        executor: tokio::runtime::Runtime,
        runtime: Runtime,
        data: RuntimeProjectData,
        project: ProjectId,
        owner: SeatId,
        task: TaskId,
        requested: Arc<std::sync::Mutex<Option<String>>>,
        provider_started: Arc<tokio::sync::Notify>,
        provider_release: Arc<tokio::sync::Notify>,
    }

    impl ComposerStartFixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("hull-start-proof-{}", Uuid::now_v7()));
            fs::create_dir_all(&root).unwrap();
            let project = ProjectId::new();
            let owner = SeatId::new();
            let task = TaskId::new();
            let route_id = RouteId::from("composer-start-proof-route");
            let source = SourceRevision::new(
                ProjectRelativePath::new("routes/composer-start-proof.toml").unwrap(),
                ContentHash::sha256(b"composer start route"),
            );
            let route = Route::new(
                route_id.clone(),
                ProviderId::from("composer-start-proof-provider"),
                "https://example.invalid",
                "fixture-model",
                Some(CredentialRef::from("fixture-credential")),
                RouteCapabilities {
                    required: CapabilityRequirements::from_iter([Capability::Streaming]),
                    available: CapabilityAvailability::from_iter([Capability::Streaming]),
                },
                DisclosureApprovals::from_iter([DisclosureCategory::Project]),
            );
            let requested = Arc::new(std::sync::Mutex::new(None));
            let provider_started = Arc::new(tokio::sync::Notify::new());
            let provider_release = Arc::new(tokio::sync::Notify::new());
            let runtime = Runtime::new(
                Store::open(root.join("hull.sqlite")).unwrap(),
                root.join("artifacts"),
                vec![route],
                vec![ProviderRegistration {
                    id: ProviderId::from("composer-start-proof-provider"),
                    name: "Start proof provider".into(),
                    adapter: Arc::new(StartProofProvider {
                        requested: requested.clone(),
                        started: provider_started.clone(),
                        release: provider_release.clone(),
                    }),
                }],
            )
            .unwrap();
            let executor = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap();
            executor
                .block_on(runtime.submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: "Start proof".into(),
                    root: Some(root.clone()),
                }))
                .unwrap();
            let data = RuntimeProjectData {
                runtime: runtime.clone(),
                executor: executor.handle().clone(),
                tracker: Arc::new(ReadTracker {
                    reads: std::sync::Mutex::new(Reads {
                        accepting: true,
                        active: 0,
                    }),
                    changed: tokio::sync::Notify::new(),
                }),
                route_settings: HostProviderRouteSettings {
                    default_route: Some(route_id.clone()),
                    route_source: Some(source),
                    request_defaults: Vec::new(),
                    configured_routes: vec![route_id.clone()],
                    route_summaries: vec![ConfiguredRouteSummary {
                        id: route_id,
                        model: "fixture-model".into(),
                        provider_name: "OpenAI",
                        has_credential_metadata: true,
                    }],
                },
                project,
                project_name: "Start proof".into(),
            };
            Self {
                root,
                executor,
                runtime,
                data,
                project,
                owner,
                task,
                requested,
                provider_started,
                provider_release,
            }
        }

        fn plan(&self, authored: &str) -> WorkStartPlan {
            WorkStartPlan {
                create: CreateWorkInput {
                    command_id: CommandId::new(),
                    task: self.task,
                    scope: Scope::new(self.project, None, None).unwrap(),
                    title: "Say only: Started reply".into(),
                    outcome: "A different outcome field that is not the prompt".into(),
                    done_condition: "The requested output is returned".into(),
                    first_obligation: QueueItemId::new(),
                    owner: self.owner,
                    source_revision: None,
                },
                seat_request_id: CommandId::new(),
                explicit_seat: None,
                authored_message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: authored.into(),
                    }],
                ),
                pin_command: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                generate_command: CommandId::new(),
            }
        }
    }

    #[test]
    fn default_route_presentation_uses_configured_model_and_reports_missing_auth_metadata() {
        let mut fixture = ComposerStartFixture::new();
        let presentation = fixture.data.default_route_presentation();
        assert_eq!(presentation.model.as_deref(), Some("fixture-model"));
        assert!(presentation.disabled_reason.is_none());

        fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;
        let presentation = fixture.data.default_route_presentation();
        assert_eq!(presentation.model.as_deref(), Some("fixture-model"));
        assert_eq!(
            presentation.disabled_reason.as_deref(),
            Some("Sign in to OpenAI to start work.")
        );
        assert_eq!(
            fixture.data.resolve_start_route().err().as_deref(),
            Some("Sign in to OpenAI to start work.")
        );
        fixture
            .executor
            .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
    }

    #[test]
    fn missing_route_credentials_reject_start_before_creating_a_seat() {
        let mut fixture = ComposerStartFixture::new();
        fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;

        let result = fixture.executor.block_on(
            fixture
                .data
                .start_work(fixture.plan("Say only: Started reply")),
        );
        assert!(matches!(
            result,
            Err(message) if message == "Sign in to OpenAI to start work."
        ));

        let snapshot = fixture
            .executor
            .block_on(fixture.runtime.seat_view_snapshot(fixture.project, 10))
            .unwrap();
        assert_eq!(snapshot.seats, Vec::default());

        fixture
            .executor
            .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        drop(fixture.data);
        drop(fixture.runtime);
        drop(fixture.executor);
        fs::remove_dir_all(fixture.root).unwrap();
    }

    #[test]
    fn start_selects_its_auto_created_seat_after_roster_refresh() {
        let fixture = ComposerStartFixture::new();
        let authored = "Say only: Started reply";

        fixture.executor.block_on(async {
            let mut started = fixture
                .data
                .start_work(fixture.plan(authored))
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
                .await
                .expect("provider received the started run");
            assert_eq!(fixture.requested.lock().unwrap().as_deref(), Some(authored));
            let mut competing_plan = fixture.plan("A second prompt");
            competing_plan.create.task = TaskId::new();
            competing_plan.explicit_seat = Some(fixture.owner);
            let competing_start = fixture.data.start_work(competing_plan).await;
            assert!(matches!(
                competing_start,
                Err(message) if message.contains("A seat could not be prepared")
            ));
            let active = fixture
                .runtime
                .seat_view_snapshot(fixture.project, 10)
                .await
                .unwrap();
            assert!(matches!(
                active.seats[0].current_run,
                ViewAvailability::Available(Some(run)) if run == started.run
            ));
            let mut started_seat_to_select = Some(started.owner.to_string());
            let refreshed_roster = crate::fixtures::AppSnapshot::from_runtime(
                fixture.data.project_name().to_owned(),
                active,
            );
            assert_eq!(
                crate::shell::selected_seat_position(
                    &refreshed_roster.seats,
                    &mut started_seat_to_select,
                    None,
                ),
                Some(0),
                "the real Start result selects its auto-created owner in the refreshed roster"
            );

            let output = tokio::time::timeout(Duration::from_secs(5), started.provisional.recv())
                .await
                .expect("provisional output arrives")
                .unwrap();
            assert_eq!(output.run, started.run);
            fixture.provider_release.notify_one();
            started.completion.await.unwrap().unwrap();
            assert!(started.finished.changed().await.is_ok());

            let transcript = fixture
                .runtime
                .transcript_content_page(fixture.project, started.run, None, 10, 16_384)
                .await
                .unwrap();
            assert!(transcript.blocks.iter().any(|block| matches!(
                block.message.content(),
                [ContentBlock::Text { text }] if text == "Started reply"
            )));
            let completed = fixture
                .runtime
                .seat_view_snapshot(fixture.project, 10)
                .await
                .unwrap();
            assert!(matches!(
                completed.seats[0].current_run,
                ViewAvailability::Available(None)
            ));
            fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        });
        drop(fixture.data);
        drop(fixture.runtime);
        drop(fixture.executor);
        fs::remove_dir_all(fixture.root).unwrap();
    }

    struct ThreadWake(thread::Thread);

    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    pub(super) fn block_on_without_tokio<F: Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = pin!(future);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return output;
            }
            assert!(
                Instant::now() < deadline,
                "Runtime bridge did not wake the GPUI-side task"
            );
            thread::park_timeout(Duration::from_millis(50));
        }
    }

    #[test]
    fn failed_reads_keep_the_selection_token_for_staleness_checks() {
        let mut selections = ProjectSelectionEpoch::default();
        let selection = selections.select(ProjectId::new());
        let failed = ProjectLoadOutcome {
            selection,
            result: Err(ProjectLoadError::Runtime),
        };
        assert_eq!(failed.selection, selection);
        assert!(failed.result.is_err());
    }

    #[test]
    fn project_adapter_lists_creates_and_rebinds_without_another_host() {
        let root = std::env::temp_dir().join(format!("hull-project-list-{}", Uuid::now_v7()));
        let workspace = root.join("workspace");
        fs::create_dir_all(&workspace).expect("workspace folder exists");
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let data = host.data();
        let listed = block_on_without_tokio(data.load_projects(0, 10));
        assert_eq!(listed.offset, 0);
        let initial = listed.result.unwrap().projects;
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].root, None);

        let project = ProjectId::new();
        let command = RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Selected workspace".into(),
            root: Some(workspace.clone()),
        };
        block_on_without_tokio(data.submit_project_command(command))
            .expect("project creation succeeds");
        let listed: ProjectListLoadOutcome = block_on_without_tokio(data.load_projects(0, 10));
        let projects = listed.result.unwrap().projects;
        let selected_item = projects.iter().find(|item| item.id == project).unwrap();
        assert_eq!(projects.len(), 2);
        assert_eq!(
            selected_item.root.as_deref(),
            Some(fs::canonicalize(&workspace).unwrap().as_path())
        );

        let selected = data.for_project(project, selected_item.name.clone());
        assert_eq!(selected.project(), project);
        assert_eq!(selected.project_name(), "Selected workspace");
        let selection = ProjectSelection::new(project, CommandId::new());
        assert!(
            block_on_without_tokio(selected.load_project(selection))
                .result
                .is_ok()
        );

        drop(selected);
        drop(data);
        host.shutdown_and_join();
        drop(host);
        fs::remove_dir_all(root).expect("database is closed before cleanup");
    }

    #[test]
    fn shared_read_admission_is_bounded_under_concurrent_callers() {
        let tracker = Arc::new(ReadTracker {
            reads: std::sync::Mutex::new(Reads {
                accepting: true,
                active: 0,
            }),
            changed: tokio::sync::Notify::new(),
        });
        let guards = Arc::new(std::sync::Mutex::new(Vec::new()));
        let ready = Arc::new(std::sync::Barrier::new(16));
        let mut threads = Vec::new();

        for _ in 0..16 {
            let tracker = tracker.clone();
            let guards = guards.clone();
            let ready = ready.clone();
            threads.push(thread::spawn(move || {
                ready.wait();
                if let ReadAdmission::Acquired(guard) = tracker.begin() {
                    guards
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(guard);
                }
            }));
        }

        for thread in threads {
            thread.join().expect("admission worker completes");
        }
        let mut guards = guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(guards.len(), MAX_ACTIVE_READS);
        assert_eq!(
            tracker
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active,
            MAX_ACTIVE_READS
        );
        assert!(matches!(tracker.begin(), ReadAdmission::Busy));
        drop(guards.drain(..));
        assert_eq!(
            tracker
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active,
            0
        );
    }

    #[test]
    fn busy_read_keeps_the_original_selection_token() {
        let root = std::env::temp_dir().join(format!("hull-u2b-busy-{}", Uuid::now_v7()));
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let data = host.data();
        let guards: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("read slot should be available"),
            })
            .collect();
        let selection = ProjectSelection::new(data.project(), CommandId::new());

        let outcome = block_on_without_tokio(data.load_project(selection));
        assert_eq!(outcome.selection, selection);
        assert!(matches!(outcome.result, Err(ProjectLoadError::Busy)));

        drop(guards);
        drop(data);
        host.shutdown_and_join();
        drop(host);
        fs::remove_dir_all(root).expect("database is closed before cleanup");
    }

    #[test]
    fn capacity_waiter_wakes_and_shutdown_closes_before_drain() {
        let tracker = Arc::new(ReadTracker {
            reads: std::sync::Mutex::new(Reads {
                accepting: true,
                active: 0,
            }),
            changed: tokio::sync::Notify::new(),
        });
        let mut guards: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("read slot should be available"),
            })
            .collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor starts");

        runtime.block_on(async {
            let waiting_tracker = tracker.clone();
            let waiter = tokio::spawn(async move { waiting_tracker.wait_for_capacity().await });
            tokio::task::yield_now().await;
            assert!(!waiter.is_finished());
            drop(guards.pop());
            assert!(waiter.await.expect("capacity waiter completes"));

            let ReadAdmission::Acquired(guard) = tracker.begin() else {
                panic!("read slot should be available after release");
            };
            let closing_tracker = tracker.clone();
            let closer = tokio::spawn(async move { closing_tracker.close_and_drain().await });
            tokio::task::yield_now().await;
            assert!(matches!(tracker.begin(), ReadAdmission::Closed));
            assert!(!closer.is_finished());
            drop(guard);
            drop(guards);
            closer.await.expect("shutdown drain completes");
        });
    }

    #[test]
    fn old_project_reads_are_stale_after_switch_and_reselect() {
        let mut selections = ProjectSelectionEpoch::default();
        let project = ProjectId::new();
        let first = selections.select(project);
        let other = selections.select(ProjectId::new());
        let second = selections.select(project);
        assert!(!selections.is_current(first));
        assert!(!selections.is_current(other));
        assert!(selections.is_current(second));
    }

    #[test]
    fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
        let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let data = host.data();
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let loaded = block_on_without_tokio(data.load_project(selection));
        assert!(loaded.result.is_ok());
        assert_eq!(loaded.selection, selection);

        let missing = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let failed = block_on_without_tokio(data.load_project(missing));
        assert!(matches!(failed.result, Err(ProjectLoadError::Runtime)));

        drop(data);
        host.shutdown_and_join();
        drop(host);
        fs::remove_dir_all(root).expect("database is closed before cleanup");
    }

    #[test]
    fn app_runtime_does_not_start_with_invalid_provider_routes() {
        let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).expect("app data directory exists");
        fs::write(root.join("provider-routes.json"), b"not valid route config")
            .expect("invalid provider routes are written");

        let Err(error) = RuntimeHost::start_at(root.clone()) else {
            panic!("invalid routes must prevent Runtime startup");
        };
        assert_eq!(error, "Provider route configuration could not be loaded");

        fs::remove_dir_all(root).expect("failed Runtime startup released the database");
    }
}
