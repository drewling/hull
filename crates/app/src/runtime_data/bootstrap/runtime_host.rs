use super::ProjectRuntimeContexts;
use super::{
    Arc, ComposerAttachments, HostProviderRouteSettings, PathBuf, ProjectId, ReadTracker, Runtime,
    RuntimeHostData, RuntimeProjectData, mpsc, oneshot, open_project_free_host_runtime,
};
use std::{
    fs,
    path::Path,
    sync::{Mutex, PoisonError},
    thread,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostStartupIssue {
    HomeDirectoryUnavailable,
    DataDirectoryUnavailable,
    LoginShellUnknown,
    LoginShellFailed,
    RuntimePreparation,
    DriverStart,
    DriverStopped,
    CoordinatorBusy,
    SqliteTooOld,
    StoreOpen,
    McpConfig,
    ProjectRoot,
    Runtime,
    Scheduler,
    PendingMessages,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct HostStartupError {
    pub(crate) issue: HostStartupIssue,
    pub(crate) backup: Option<String>,
}

impl From<HostStartupIssue> for HostStartupError {
    fn from(issue: HostStartupIssue) -> Self {
        Self {
            issue,
            backup: None,
        }
    }
}

pub struct RuntimeHost {
    data: RuntimeHostData,
    selected_project: Option<(ProjectId, String)>,
    root: PathBuf,
    data_reset: Option<String>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    driver: Option<thread::JoinHandle<()>>,
    shutdown_complete: Mutex<Option<oneshot::Receiver<()>>>,
    #[cfg(windows)]
    quick_entry_requests:
        Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<hull_cli::QuickEntryIntent>>>,
}

struct InitializedRuntime {
    runtime: Runtime,
    project_contexts: Arc<ProjectRuntimeContexts>,
    route_settings: HostProviderRouteSettings,
    selected_project: Option<(ProjectId, String)>,
    data_reset: Option<String>,
    user_root: Option<PathBuf>,
    shell_environment: hull_runtime::ShellEnvironment,
}

impl RuntimeHost {
    pub(crate) fn app_data_dir() -> Result<PathBuf, HostStartupError> {
        hull_cli::default_data_dir().map_err(|_| HostStartupIssue::HomeDirectoryUnavailable.into())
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
    ) -> Result<Self, HostStartupError> {
        let host_root = root.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel();
        let (shutdown_complete_tx, shutdown_complete_rx) = oneshot::channel();
        #[cfg(windows)]
        let (quick_entry_sender, quick_entry_requests) = tokio::sync::mpsc::unbounded_channel();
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
                        .send(Err(HostStartupIssue::RuntimePreparation.into()))
                        .is_err()
                    {
                        tracing::debug!("Runtime startup receiver was dropped");
                    }
                    return;
                };
                let InitializedRuntime {
                    runtime,
                    project_contexts,
                    route_settings,
                    selected_project,
                    data_reset,
                    user_root,
                    shell_environment,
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
                let data = RuntimeHostData {
                    runtime: runtime.clone(),
                    project_contexts: project_contexts.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
                    user_root,
                    shell_environment: Some(shell_environment),
                    route_settings,
                    composer_attachments: ComposerAttachments::default(),
                };
                let cli_stop = tokio_util::sync::CancellationToken::new();
                let cli_server = tokio.spawn({
                    let (runtime, contexts, root, stop) = (
                        runtime.clone(),
                        project_contexts.clone(),
                        root.clone(),
                        cli_stop.clone(),
                    );
                    async move {
                        #[cfg(windows)]
                        let result = hull_cli::serve_cli_with_quick_entry(
                            runtime, contexts, root, stop, quick_entry_sender,
                        ).await;
                        #[cfg(not(windows))]
                        let result = hull_cli::serve_cli(runtime, contexts, root, stop).await;
                        if let Err(error) = result {
                            tracing::error!(%error, "CLI socket stopped; the hull command runs standalone");
                        }
                    }
                });
                eprintln!("hull: publishing runtime host");
                if ready_tx
                    .send(Ok((data, selected_project, data_reset)))
                    .is_err()
                {
                    tokio.block_on(async {
                        stop_cli_server(&cli_stop, cli_server).await;
                        tracker.close_and_drain().await;
                        project_contexts.shutdown().await;
                    });
                    return;
                }
                tokio.block_on(async move {
                    stop_host_and_drain(&tracker, stop_rx, (&cli_stop, cli_server)).await;
                    project_contexts.shutdown().await;
                    if shutdown_complete_tx.send(()).is_err() {
                        tracing::debug!("Runtime shutdown completion receiver was dropped");
                    }
                });
            })
            .map_err(|_| HostStartupIssue::DriverStart)?;
        let (data, selected_project, data_reset) = ready_rx
            .recv()
            .map_err(|_| HostStartupIssue::DriverStopped)??;
        Ok(Self {
            data,
            selected_project,
            root: host_root,
            data_reset,
            stop: Mutex::new(Some(stop_tx)),
            driver: Some(driver),
            shutdown_complete: Mutex::new(Some(shutdown_complete_rx)),
            #[cfg(windows)]
            quick_entry_requests: Mutex::new(Some(quick_entry_requests)),
        })
    }

    #[cfg(windows)]
    pub(crate) fn take_quick_entry_requests(
        &self,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<hull_cli::QuickEntryIntent>> {
        self.quick_entry_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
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

    fn request_stop(&self) {
        if let Some(stop) = self
            .stop
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            && stop.send(()).is_err()
        {
            tracing::debug!("Runtime driver already stopped");
        }
    }

    /// Stops admission and waits for the host driver to drain admitted work.
    ///
    /// This is intentionally separate from GPUI's app-quit hook: native app-quit hooks have a
    /// short platform timeout and cannot safely wait for a provider response.
    pub(crate) async fn shutdown_and_drain(&self) {
        self.request_stop();
        let complete = self
            .shutdown_complete
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(complete) = complete
            && complete.await.is_err()
        {
            tracing::warn!("Runtime driver stopped before completing shutdown");
        }
    }

    #[cfg(test)]
    pub(super) fn shutdown_and_join(&mut self) {
        self.request_stop();
        if let Some(driver) = self.driver.take() {
            let _test_result = driver.join();
        }
    }
}

pub(super) async fn stop_host_and_drain(
    tracker: &ReadTracker,
    stop: oneshot::Receiver<()>,
    (cli_stop, cli_server): (
        &tokio_util::sync::CancellationToken,
        tokio::task::JoinHandle<()>,
    ),
) {
    if stop.await.is_err() {
        tracing::debug!("Runtime shutdown sender was dropped");
    }
    stop_cli_server(cli_stop, cli_server).await;
    tracker.close_and_drain().await;
}

async fn stop_cli_server(
    stop: &tokio_util::sync::CancellationToken,
    server: tokio::task::JoinHandle<()>,
) {
    stop.cancel();
    if server.await.is_err() {
        tracing::error!("CLI socket server stopped unexpectedly");
    }
}

impl Drop for RuntimeHost {
    fn drop(&mut self) {
        self.request_stop();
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

fn host_runtime_startup_error(error: hull_runtime::OpenHostRuntimeError) -> HostStartupError {
    let error = match error {
        hull_runtime::OpenHostRuntimeError::DataReset { backup, source } => {
            let mut error = host_runtime_startup_error(*source);
            error.backup = Some(backup);
            return error;
        }
        error => error,
    };
    let issue = match error {
        hull_runtime::OpenHostRuntimeError::CoordinatorBusy { .. } => {
            HostStartupIssue::CoordinatorBusy
        }
        hull_runtime::OpenHostRuntimeError::SqliteTooOld { .. } => HostStartupIssue::SqliteTooOld,
        hull_runtime::OpenHostRuntimeError::DataUnavailable { .. }
        | hull_runtime::OpenHostRuntimeError::DataReset { .. } => HostStartupIssue::StoreOpen,
        hull_runtime::OpenHostRuntimeError::McpConfig(_) => HostStartupIssue::McpConfig,
        hull_runtime::OpenHostRuntimeError::ProjectRoot(_) => HostStartupIssue::ProjectRoot,
        hull_runtime::OpenHostRuntimeError::Runtime(_) => HostStartupIssue::Runtime,
    };
    issue.into()
}

fn initialize_runtime(
    tokio: &tokio::runtime::Runtime,
    root: &Path,
    shell_path: &Path,
    inherited_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<InitializedRuntime, HostStartupError> {
    eprintln!("hull: opening data dir");
    let _startup_data_root_guard = hull_runtime::prepare_data_root(root)
        .map_err(|_| HostStartupIssue::DataDirectoryUnavailable)?;
    eprintln!("hull: capturing login shell");
    let shell_environment = tokio
        .block_on(hull_runtime::capture_login_shell_environment(
            shell_path,
            inherited_environment,
            cancellation,
        ))
        .map_err(|_| {
            eprintln!("hull: could not load login shell environment");
            HostStartupIssue::LoginShellFailed
        })?;
    let user_root = shell_environment.user_root().map(Path::to_owned);
    let terminal_environment = shell_environment.clone();
    let open_host = || {
        eprintln!("hull: opening host runtime");
        tokio
            .block_on(async {
                #[cfg(windows)]
                if let Some(nonce) = std::env::var_os(
                    hull_runtime::update::windows_transaction::health::ACTIVATION_NONCE_ENV,
                ) {
                    return hull_runtime::open_gated_update_host_runtime(
                        root,
                        shell_environment,
                        nonce.to_string_lossy().into_owned(),
                    )
                    .await;
                }
                open_project_free_host_runtime(root, shell_environment).await
            })
            .map_err(|error| {
                let error = host_runtime_startup_error(error);
                tracing::error!(issue = ?error.issue, "host Runtime startup failed");
                error
            })
    };
    #[cfg(feature = "offscreen-capture")]
    let opened = if std::env::var("HULL_CAPTURE_FAILED_IMAGE").as_deref() == Ok("1")
        && std::env::var_os("HULL_OFFSCREEN_SCENARIO").is_some()
    {
        crate::offscreen_capture::failed_image_runtime(tokio, root)?
    } else {
        open_host()?
    };
    #[cfg(not(feature = "offscreen-capture"))]
    let opened = open_host()?;
    eprintln!("hull: host runtime opened; restoring project context");
    let runtime = opened.runtime;
    let route_settings = opened.route_settings;
    let selected_project = load_saved_project_id(root).and_then(|project| {
        tokio
            .block_on(runtime.project_roster(project, 1))
            .ok()
            .map(|roster| (project, roster.project.name))
    });
    // A due wake can open the same project and synchronize its team file during startup.
    eprintln!("hull: recovering selected project lead");
    recover_selected_project(tokio, &runtime, selected_project.as_ref());
    let project_contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(root.to_owned()),
        runtime.clone(),
    ));
    eprintln!("hull: starting routine scheduler");
    tokio
        .block_on(async { runtime.start_routine_scheduler(Some(&project_contexts)) })
        .map_err(|_| HostStartupError {
            issue: HostStartupIssue::Scheduler,
            backup: opened.data_reset.clone(),
        })?;
    eprintln!("hull: routine scheduler started; restoring pending projects");
    tokio
        .block_on(runtime.open_projects_with_pending_messages(root))
        .map_err(|_| HostStartupError {
            issue: HostStartupIssue::PendingMessages,
            backup: opened.data_reset.clone(),
        })?;
    eprintln!("hull: pending projects restored");
    Ok(InitializedRuntime {
        runtime,
        project_contexts,
        route_settings,
        selected_project,
        data_reset: opened.data_reset,
        user_root,
        shell_environment: terminal_environment,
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
