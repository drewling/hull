#[path = "decisions.rs"]
mod decisions;
#[path = "new_work.rs"]
pub(crate) mod new_work;
#[path = "project_home.rs"]
mod project_home;
#[path = "seat_control.rs"]
mod seat_control;
#[path = "terminal.rs"]
pub(crate) mod terminal;
#[path = "transcript.rs"]
mod transcript;
pub(crate) use decisions::{AnswerSubmissionError, InboxCountOutcome};
pub(crate) use project_home::ProjectHomeLoadOutcome;
pub(crate) use seat_control::SeatControlRequest;

use hull_core::{CommandId, ProjectId, SeatViewSnapshot};
use hull_runtime::{
    CommandReceipt, ProjectListPage, ProviderUsageSnapshot, Runtime, RuntimeCommand, RuntimeError,
    ShutdownMode, load_host_provider_routes,
};
use hull_store::{Store, StoreError};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    thread,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, oneshot},
    task::JoinError,
};
use uuid::Uuid;

pub const PROJECT_SEAT_LIMIT: usize = 500;
pub const MAX_ACTIVE_READS: usize = 4;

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
    project: ProjectId,
    project_name: String,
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
                runtime.provider_usage_snapshot().await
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

    #[allow(
        dead_code,
        reason = "Consumed by the New Work composer when its AppShell mount lands"
    )]
    pub async fn submit_work_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommandReceipt, ProjectCommandError> {
        if !matches!(
            &command,
            RuntimeCommand::CreateWork { input } if input.scope.project() == self.project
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

    pub async fn wait_for_read_capacity(&self) -> bool {
        self.tracker.wait_for_capacity().await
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
                let (runtime, project, project_name) = match initialize_runtime(&tokio, &root) {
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
) -> Result<(Runtime, ProjectId, String), String> {
    fs::create_dir_all(root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let project = load_or_create_project_id(root)?;
    let store = Store::open(root.join("hull.sqlite"))
        .map_err(|_| "Hull database could not be opened".to_owned())?;
    let host_routes = load_host_provider_routes(root)
        .map_err(|_| "Provider route configuration could not be loaded".to_owned())?;
    let runtime = Runtime::new(
        store,
        root.join("artifacts"),
        host_routes.routes,
        host_routes.providers,
    )
    .map_err(|_| "Hull Runtime could not start".to_owned())?;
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
    Ok((runtime, project, project_name))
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
    };
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::RuntimeCommand;
    use std::{
        fs,
        future::Future,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread,
        time::{Duration, Instant},
    };
    use uuid::Uuid;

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
