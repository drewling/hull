use super::ProjectRuntimeContexts;
use super::{
    Arc, HostProviderRouteSettings, PathBuf, ProjectId, ReadTracker, Runtime, RuntimeHostData,
    RuntimeProjectData, mpsc, oneshot, open_project_free_host_runtime,
};
use gpui::Global;
#[cfg(test)]
use std::sync::Mutex;
use std::{fs, path::Path, thread};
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
    user_root: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct RuntimeHostGlobal(pub(crate) Arc<RuntimeHost>);

impl Global for RuntimeHostGlobal {}

impl RuntimeHost {
    pub(crate) fn app_data_dir() -> Result<PathBuf, String> {
        app_data_dir()
    }

    pub(crate) fn uses_data_dir(&self, root: &Path) -> bool {
        self.root == root
    }

    pub(crate) fn shares_data_dir_with(&self, other: &Self) -> bool {
        self.root == other.root
    }

    pub(crate) fn start_at(
        root: PathBuf,
        shell_path: PathBuf,
        inherited_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> Result<Self, String> {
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
                    if ready_tx
                        .send(Err("Runtime executor could not start".to_owned()))
                        .is_err()
                    {
                        tracing::debug!("Runtime startup receiver was dropped");
                    }
                    return;
                };
                let InitializedRuntime {
                    runtime,
                    route_settings,
                    selected_project,
                    data_reset,
                    user_root,
                } = match initialize_runtime(
                    &tokio,
                    &root,
                    &shell_path,
                    inherited_environment,
                    cancellation,
                ) {
                    Ok(initialized) => initialized,
                    Err(error) => {
                        if ready_tx.send(Err(error)).is_err() {
                            tracing::debug!("Runtime startup receiver was dropped");
                        }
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
                recover_selected_project(&tokio, &runtime, selected_project.as_ref());
                let data = RuntimeHostData {
                    runtime: runtime.clone(),
                    project_contexts: project_contexts.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
                    user_root,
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
                        if wake_stop_tx.send(()).is_err() {
                            tracing::debug!("Wake consumer already stopped");
                        }
                        if wake_consumer.await.is_err() {
                            tracing::error!("App wake consumer stopped unexpectedly");
                        }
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

    #[cfg(test)]
    pub(super) fn shutdown_and_join(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _test_result = stop.send(());
        }
        if let Some(driver) = self.driver.take() {
            let _test_result = driver.join();
        }
    }
}

pub(super) async fn stop_host_and_drain(
    tracker: &ReadTracker,
    stop: oneshot::Receiver<()>,
    wake_stop: oneshot::Sender<()>,
    wake_consumer: tokio::task::JoinHandle<()>,
) {
    if stop.await.is_err() {
        tracing::debug!("Runtime shutdown sender was dropped");
    }
    tracker.close_and_drain().await;
    if wake_stop.send(()).is_err() {
        tracing::debug!("Wake consumer already stopped");
    }
    if wake_consumer.await.is_err() {
        tracing::error!("App wake consumer stopped unexpectedly");
    }
}

impl Drop for RuntimeHost {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take()
            && stop.send(()).is_err()
        {
            tracing::debug!("Runtime driver already stopped");
        }
        if let Some(driver) = self.driver.take()
            && thread::Builder::new()
                .name("hull-runtime-reaper".to_owned())
                .spawn(move || {
                    if driver.join().is_err() {
                        tracing::error!("Runtime driver thread panicked");
                    }
                })
                .is_err()
        {
            tracing::error!("Could not start runtime driver reaper");
        }
    }
}

fn host_runtime_startup_error(
    error: &hull_runtime::OpenHostRuntimeError,
) -> (&'static str, &'static str) {
    match error {
        hull_runtime::OpenHostRuntimeError::DataReset { source, .. } => {
            host_runtime_startup_error(source)
        }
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
        hull_runtime::OpenHostRuntimeError::Runtime(_) => ("runtime", "Hull could not start"),
    }
}

fn initialize_runtime(
    tokio: &tokio::runtime::Runtime,
    root: &Path,
    shell_path: &Path,
    inherited_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<InitializedRuntime, String> {
    fs::create_dir_all(root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let shell_environment = tokio
        .block_on(hull_runtime::capture_login_shell_environment(
            shell_path,
            inherited_environment,
            cancellation,
        ))
        .map_err(|_| "Hull could not load your login shell environment.".to_owned())?;
    let user_root = shell_environment.user_root().map(Path::to_owned);
    let opened = tokio
        .block_on(open_project_free_host_runtime(root, shell_environment))
        .map_err(|error| {
            let (category, message) = host_runtime_startup_error(&error);
            tracing::error!(category, "host Runtime startup failed");
            let backup = match &error {
                hull_runtime::OpenHostRuntimeError::DataReset { backup, .. } => Some(backup),
                _ => None,
            };
            match backup {
                Some(backup) => {
                    format!("{message}. Hull moved your old data to {backup} in the data folder.")
                }
                None => message.to_owned(),
            }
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
        .map_err(|_| match &opened.data_reset {
            Some(backup) => format!("Hull routine scheduler could not start. Hull moved your old data to {backup} in the data folder."),
            None => "Hull routine scheduler could not start".to_owned(),
        })?;
    tokio
        .block_on(runtime.open_projects_with_pending_messages(root))
        .map_err(|_| match &opened.data_reset {
            Some(backup) => format!("Hull could not deliver saved messages. Hull moved your old data to {backup} in the data folder."),
            None => "Hull could not deliver saved messages".to_owned(),
        })?;
    Ok(InitializedRuntime {
        runtime,
        route_settings,
        selected_project,
        data_reset: opened.data_reset,
        user_root,
    })
}

fn recover_selected_project(
    tokio: &tokio::runtime::Runtime,
    runtime: &Runtime,
    selected_project: Option<&(ProjectId, String)>,
) {
    let Some((project, _)) = selected_project else {
        return;
    };
    let project = *project;
    tokio.block_on(async {
        if let Err(error) = runtime.ensure_default_project_lead(project).await {
            tracing::warn!(%project, %error, "lead team management is unavailable; ordinary project work remains available");
        }
    });
}

fn app_data_dir() -> Result<PathBuf, String> {
    let home =
        std::env::var_os("HOME").ok_or_else(|| "Home directory is unavailable".to_owned())?;
    Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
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
        let Err(message) = crate::runtime_data::test_support::start_test_host(data_dir) else {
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
}
