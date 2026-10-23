use hull_core::{CommandId, ProjectId, SeatViewSnapshot};
use hull_runtime::{Runtime, RuntimeCommand, RuntimeError, ShutdownMode};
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
    pub const fn request_id(self) -> CommandId {
        self.request_id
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
    Runtime(RuntimeError),
    ExecutorStopped,
}

impl From<RuntimeError> for ProjectLoadError {
    fn from(error: RuntimeError) -> Self {
        Self::Runtime(error)
    }
}

pub struct ProjectLoadOutcome {
    pub selection: ProjectSelection,
    pub result: Result<SeatViewSnapshot, ProjectLoadError>,
}

struct Reads {
    accepting: bool,
    active: usize,
}

struct ReadTracker {
    reads: Mutex<Reads>,
    changed: Notify,
}

impl ReadTracker {
    fn begin(self: &Arc<Self>) -> Option<ReadGuard> {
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

    async fn close_and_drain(&self) {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .accepting = false;
        loop {
            let changed = self.changed.notified();
            if self
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active
                == 0
            {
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
    pub fn project(&self) -> ProjectId {
        self.project
    }
    pub fn project_name(&self) -> &str {
        &self.project_name
    }

    pub async fn load_project(&self, selection: ProjectSelection) -> ProjectLoadOutcome {
        let Some(guard) = self.tracker.begin() else {
            return ProjectLoadOutcome {
                selection,
                result: Err(ProjectLoadError::ExecutorStopped),
            };
        };
        let runtime = self.runtime.clone();
        let project = selection.project;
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
}

fn map_join_error(_: JoinError) -> ProjectLoadError {
    ProjectLoadError::ExecutorStopped
}

pub struct RuntimeHost {
    data: RuntimeProjectData,
    stop: Option<oneshot::Sender<()>>,
    driver: Option<thread::JoinHandle<()>>,
}

static SHARED_RUNTIME_HOST: OnceLock<Mutex<Weak<RuntimeHost>>> = OnceLock::new();

impl RuntimeHost {
    pub fn shared() -> Result<Arc<Self>, String> {
        let shared = SHARED_RUNTIME_HOST.get_or_init(|| Mutex::new(Weak::new()));
        let mut shared_host = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(host) = shared_host.upgrade() {
            return Ok(host);
        }
        let host = Arc::new(Self::start()?);
        *shared_host = Arc::downgrade(&host);
        Ok(host)
    }

    pub fn start() -> Result<Self, String> {
        Self::start_at(app_data_dir()?)
    }

    fn start_at(root: PathBuf) -> Result<Self, String> {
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
    fs::create_dir_all(&root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let project = load_or_create_project_id(&root)?;
    let store = Store::open(root.join("hull.sqlite"))
        .map_err(|_| "Hull database could not be opened".to_owned())?;
    let runtime = Runtime::new(store, root.join("artifacts"), Vec::new(), Vec::new())
        .map_err(|_| "Hull Runtime could not start".to_owned())?;
    let project_name = tokio
        .block_on(async {
            match runtime.project_roster(project, 1).await {
                Ok(roster) => Ok(roster.project.name),
                Err(RuntimeError::Store(StoreError::ProjectNotFound)) => runtime
                    .submit(RuntimeCommand::CreateProject {
                        command_id: CommandId::new(),
                        project,
                        name: "My workspace".to_owned(),
                    })
                    .await
                    .map(|_| "My workspace".to_owned()),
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
        return Ok(PathBuf::from(home).join("Library/Application Support/Hull"));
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
        ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
    };
    use hull_core::{CommandId, ProjectId};
    use hull_runtime::RuntimeError;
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

    fn block_on_without_tokio<F: Future>(future: F) -> F::Output {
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
            result: Err(ProjectLoadError::Runtime(RuntimeError::ShuttingDown)),
        };
        assert_eq!(failed.selection, selection);
        assert!(failed.result.is_err());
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
        assert!(matches!(failed.result, Err(ProjectLoadError::Runtime(_))));

        drop(data);
        host.shutdown_and_join();
        drop(host);
        fs::remove_dir_all(root).expect("database is closed before cleanup");
    }
}
