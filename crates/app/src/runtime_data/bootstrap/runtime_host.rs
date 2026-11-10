use super::{
    Arc, HostProviderRouteSettings, Mutex, PathBuf, ProjectId, ReadTracker, Runtime,
    RuntimeHostData, RuntimeProjectData, mpsc, oneshot, open_project_free_host_runtime,
};
use super::{ProjectRecoveryIssue, ProjectRuntimeContexts};
use std::{
    fs,
    path::Path,
    sync::{OnceLock, Weak},
    thread,
};
use uuid::Uuid;

pub struct RuntimeHost {
    data: RuntimeHostData,
    selected_project: Option<(ProjectId, String)>,
    root: PathBuf,
    data_reset: Option<String>,
    stop: Option<oneshot::Sender<()>>,
    driver: Option<thread::JoinHandle<()>>,
}

struct InitializedRuntime {
    runtime: Runtime,
    route_settings: HostProviderRouteSettings,
    selected_project: Option<(ProjectId, String)>,
    data_reset: Option<String>,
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

    pub(super) fn start_at(root: PathBuf) -> Result<Self, String> {
        let host_root = root.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel();
        let (wake_stop_tx, wake_stop_rx) = oneshot::channel();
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
                let InitializedRuntime {
                    runtime,
                    route_settings,
                    selected_project,
                    data_reset,
                } = match initialize_runtime(&tokio, &root) {
                    Ok(initialized) => initialized,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let tracker = Arc::new(ReadTracker::new());
                let wake_routes = route_settings.clone();
                let project_contexts = Arc::new(ProjectRuntimeContexts::new(
                    root.clone(),
                    None,
                    runtime.clone(),
                    wake_routes,
                ));
                recover_selected_project(
                    &tokio,
                    &runtime,
                    &project_contexts,
                    selected_project.as_ref(),
                );
                let data = RuntimeHostData {
                    runtime: runtime.clone(),
                    project_contexts: project_contexts.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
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
                    route_settings,
                };
                let wake_consumer = tokio.spawn(super::wake_consumer::run(
                    project_contexts.clone(),
                    wake_stop_rx,
                ));
                if ready_tx
                    .send(Ok((data, selected_project, data_reset)))
                    .is_err()
                {
                    tokio.block_on(async {
                        tracker.close_and_drain().await;
                        let _ = wake_stop_tx.send(());
                        let _ = wake_consumer.await;
                        project_contexts.shutdown().await;
                    });
                    return;
                }
                tokio.block_on(async move {
                    stop_host_and_drain(&tracker, stop_rx, wake_stop_tx, wake_consumer).await;
                    project_contexts.shutdown().await;
                });
            })
            .map_err(|_| "Runtime driver thread could not start".to_owned())?;
        let (data, selected_project, data_reset) = ready_rx
            .recv()
            .map_err(|_| "Runtime driver stopped during startup".to_owned())??;
        Ok(Self {
            data,
            selected_project,
            root: host_root,
            data_reset,
            stop: Some(stop_tx),
            driver: Some(driver),
        })
    }

    pub(crate) fn data_reset(&self) -> Option<&str> {
        self.data_reset.as_deref()
    }

    pub fn data(&self) -> RuntimeHostData {
        self.data.clone()
    }

    pub fn selected_project_data(&self) -> Option<RuntimeProjectData> {
        self.selected_project
            .as_ref()
            .map(|(project, name)| self.data.for_project(*project, name.clone()))
    }

    pub(crate) fn hull_conversation_controller(&self) -> super::super::HullConversationController {
        super::super::HullConversationController::from_host(
            self.data.runtime.clone(),
            self.data.executor.clone(),
            self.data.tracker.clone(),
        )
    }

    #[cfg(test)]
    pub(super) fn shutdown_and_join(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(driver) = self.driver.take() {
            let _ = driver.join();
        }
    }
}

pub(super) async fn stop_host_and_drain(
    tracker: &ReadTracker,
    stop: oneshot::Receiver<()>,
    wake_stop: oneshot::Sender<()>,
    wake_consumer: tokio::task::JoinHandle<()>,
) {
    let _ = stop.await;
    tracker.close_and_drain().await;
    let _ = wake_stop.send(());
    if let Err(error) = wake_consumer.await {
        tracing::error!(%error, "app wake consumer stopped unexpectedly");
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

fn host_runtime_startup_error(
    error: &hull_runtime::OpenHostRuntimeError,
) -> (&'static str, &'static str) {
    match error {
        hull_runtime::OpenHostRuntimeError::Store(error)
            if error.is_kind(&hull_runtime::StoreError::CoordinatorAlreadyRunning) =>
        {
            (
                "store_coordinator_busy",
                "Hull is already open. Focus the existing window to continue.",
            )
        }
        hull_runtime::OpenHostRuntimeError::Store(error)
            if error.is_kind(&hull_runtime::StoreError::SqliteTooOld {
                found: String::new(),
            }) =>
        {
            (
                "store_sqlite_too_old",
                "This database needs a newer SQLite version. Update Hull, then try again.",
            )
        }
        hull_runtime::OpenHostRuntimeError::Store(_) => (
            "store_open",
            "Hull could not open its database. Keep the data folder unchanged, then restart Hull.",
        ),
        hull_runtime::OpenHostRuntimeError::ProviderConfig(_) => (
            "provider_config",
            "Provider route configuration could not be loaded",
        ),
        hull_runtime::OpenHostRuntimeError::McpConfig(_) => (
            "mcp_config",
            "Project MCP configuration could not be loaded",
        ),
        hull_runtime::OpenHostRuntimeError::ProjectRoot(_) => {
            ("project_root", "Project directory could not be opened")
        }
        hull_runtime::OpenHostRuntimeError::Runtime(hull_runtime::RuntimeError::McpSetup) => (
            "mcp_setup",
            "A configured project MCP server could not connect",
        ),
        hull_runtime::OpenHostRuntimeError::Runtime(_) => ("runtime", "Hull could not start"),
    }
}

fn initialize_runtime(
    tokio: &tokio::runtime::Runtime,
    root: &Path,
) -> Result<InitializedRuntime, String> {
    fs::create_dir_all(root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let opened = tokio
        .block_on(open_project_free_host_runtime(root))
        .map_err(|error| {
            let (category, message) = host_runtime_startup_error(&error);
            tracing::error!(category, "host Runtime startup failed");
            message.to_owned()
        })?;
    let runtime = opened.runtime;
    let route_settings = opened.route_settings;
    let selected_project = load_saved_project_id(root).and_then(|project| {
        tokio
            .block_on(runtime.project_roster(project, 1))
            .ok()
            .map(|roster| (project, roster.project.name))
    });
    tokio
        .block_on(async { runtime.start_routine_scheduler() })
        .map_err(|_| "Hull routine scheduler could not start".to_owned())?;
    tokio
        .block_on(runtime.open_projects_with_pending_messages(root))
        .map_err(|_| "Hull could not deliver saved messages".to_owned())?;
    Ok(InitializedRuntime {
        runtime,
        route_settings,
        selected_project,
        data_reset: opened.data_reset,
    })
}

fn recover_selected_project(
    tokio: &tokio::runtime::Runtime,
    runtime: &Runtime,
    project_contexts: &ProjectRuntimeContexts,
    selected_project: Option<&(ProjectId, String)>,
) {
    let Some((project, _)) = selected_project else {
        return;
    };
    let project = *project;
    tokio.block_on(async {
        if let Err(error) = runtime.reconcile_startup(project, 10_000).await {
            project_contexts
                .record_reconciliation(project, Some(ProjectRecoveryIssue::StartupRecoveryPaused))
                .await;
            tracing::warn!(%project, %error, "startup recovery is paused; project remains readable");
        } else if let Err(error) = runtime.ensure_default_project_lead(project).await {
            tracing::warn!(%project, %error, "lead team management is unavailable; ordinary project work remains available");
        }
    });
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

fn load_saved_project_id(root: &Path) -> Option<ProjectId> {
    let path = root.join("project-id");
    match fs::read_to_string(path) {
        Ok(value) => {
            if let Ok(id) = Uuid::parse_str(value.trim()) {
                Some(ProjectId::from_uuid(id))
            } else {
                tracing::warn!(
                    "saved project selection is invalid; opening host without a project"
                );
                None
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            tracing::warn!("saved project selection is unreadable; opening host without a project");
            None
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use hull_runtime::{OpenHostRuntimeError, StoreError};

    #[test]
    fn second_hull_start_shows_focus_hint_and_other_store_errors_stay_safe() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir(&data_dir).unwrap();
        let existing_store = hull_runtime::Store::open(data_dir.join("hull.sqlite"))
            .expect("first Hull owns the Store coordinator");
        let Err(message) = RuntimeHost::start_at(data_dir) else {
            panic!("second Hull startup must fail while the first owns the Store");
        };
        assert_eq!(
            message,
            "Hull is already open. Focus the existing window to continue."
        );
        drop(existing_store);

        let sqlite_error = OpenHostRuntimeError::Store(StoreError::SqliteTooOld {
            found: "private-version-detail".to_owned(),
        });
        let (category, message) = host_runtime_startup_error(&sqlite_error);
        assert_eq!(category, "store_sqlite_too_old");
        assert!(message.contains("Update Hull"));
        assert!(!message.contains("private-version-detail"));

        let unknown_store_error = OpenHostRuntimeError::Store(StoreError::Io(
            std::io::Error::other("/private/data/path"),
        ));
        let (category, message) = host_runtime_startup_error(&unknown_store_error);
        assert_eq!(category, "store_open");
        assert!(message.contains("Keep the data folder unchanged"));
        assert!(!message.contains("/private/data/path"));
        assert!(!message.contains("Hull is already open"));
    }

    #[test]
    fn next_host_start_settles_interrupted_work_in_the_saved_project() {
        use hull_core::{
            AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, ProjectRelativePath,
            QueueItemId, RunContext, RunId, Scope, SourceRevision, TaskId,
        };

        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let project = ProjectId::new();
        let owner = hull_core::SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );

        let store = hull_runtime::Store::open(data_dir.join("hull.sqlite")).unwrap();
        store
            .create_project(
                CommandId::new(),
                project,
                "Restart recovery project",
                std::path::Path::new("/project"),
            )
            .unwrap();
        store
            .create_seat(CommandId::new(), project, owner, "Restart worker", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Interrupted work",
                QueueItemId::new(),
                owner,
            )
            .unwrap();
        store
            .begin_run(RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                owner,
                vec![source_revision.clone()],
            ))
            .unwrap();
        store
            .start_attempt(
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                None,
            )
            .unwrap();
        drop(store);
        fs::write(data_dir.join("project-id"), project.to_string()).unwrap();

        let mut host = RuntimeHost::start_at(data_dir).expect("the next app host starts");
        let snapshot = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(host.data.runtime.startup_snapshot(project, 100))
            .unwrap();

        assert!(snapshot.runs.iter().any(|record| {
            record.context.run == run && record.state == hull_core::RunState::Interrupted
        }));
        assert!(snapshot.attempts.iter().any(|record| {
            record.run == run
                && record.attempt == attempt
                && record.state == hull_core::AttemptState::Interrupted
        }));

        host.shutdown_and_join();
    }
}
