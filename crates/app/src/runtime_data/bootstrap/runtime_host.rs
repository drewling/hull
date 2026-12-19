use super::ProjectRuntimeContexts;
use super::{
    Arc, ComposerAttachments, HostProviderRouteSettings, PathBuf, ReadTracker, Runtime,
    RuntimeHostData, mpsc, oneshot, open_project_free_host_runtime,
};
use hull_runtime::ShutdownMode;
use std::thread;
use std::{
    fs,
    path::Path,
    sync::{Mutex, PoisonError},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostStartupIssue {
    HomeDirectoryUnavailable,
    DataDirectoryUnavailable,
    LoginShellUnknown,
    RuntimePreparation,
    DriverStart,
    DriverStopped,
    CoordinatorBusy,
    SqliteTooOld,
    NewerData,
    StoreOpen,
    McpConfig,
    ProjectRoot,
    Runtime,
    Scheduler,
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
    root: PathBuf,
    data_reset: Option<String>,
    stop: Mutex<Option<oneshot::Sender<ShutdownMode>>>,
    driver: Option<thread::JoinHandle<()>>,
    shutdown_retry: tokio::sync::mpsc::UnboundedSender<ShutdownMode>,
    shutdown_complete: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Result<(), String>>>,
}

#[derive(Clone)]
pub(super) struct ShellEnvironmentCapture {
    pub(super) state: hull_runtime::ShellEnvironmentState,
    shell_path: PathBuf,
    inherited_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    cancellation: tokio_util::sync::CancellationToken,
    task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

struct ShellCaptureCompletion(hull_runtime::ShellEnvironmentState);

impl Drop for ShellCaptureCompletion {
    fn drop(&mut self) {
        self.0.capture_finished();
    }
}

impl ShellEnvironmentCapture {
    pub(super) fn new(
        shell_path: PathBuf,
        inherited_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> Self {
        let state = hull_runtime::ShellEnvironmentState::default();
        state.capture_started();
        Self {
            state,
            shell_path,
            inherited_environment,
            cancellation,
            task: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn start(&self, executor: &tokio::runtime::Handle, runtime: &Runtime) {
        let mut task = self.task.lock().unwrap_or_else(PoisonError::into_inner);
        if task.as_ref().is_some_and(|task| !task.is_finished()) || self.cancellation.is_cancelled()
        {
            return;
        }
        let shell_path = self.shell_path.clone();
        let inherited_environment = self.inherited_environment.clone();
        let cancellation = self.cancellation.clone();
        let runtime = runtime.clone();
        let state = self.state.clone();
        state.capture_started();
        *task = Some(executor.spawn(async move {
            let _completion = ShellCaptureCompletion(state);
            match hull_runtime::capture_login_shell_environment(
                &shell_path,
                inherited_environment,
                cancellation,
            )
            .await
            {
                Ok(environment) => runtime.replace_shell_environment(environment),
                Err(error) => tracing::warn!(%error, "login shell environment is unavailable; repair it, then retry the action"),
            }
        }));
    }

    async fn shutdown(&self) {
        self.cancellation.cancel();
        let task = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = task
            && task.await.is_err()
        {
            tracing::debug!("login shell capture task stopped before completion");
        }
    }
}

struct InitializedRuntime {
    runtime: Runtime,
    project_contexts: Arc<ProjectRuntimeContexts>,
    route_settings: HostProviderRouteSettings,
    data_reset: Option<String>,
    shell_capture: ShellEnvironmentCapture,
}

impl RuntimeHost {
    pub(crate) fn app_data_dir() -> Result<PathBuf, HostStartupError> {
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
    ) -> Result<Self, HostStartupError> {
        let host_root = root.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel();
        let (shutdown_retry_tx, mut shutdown_retry_rx) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown_complete_tx, shutdown_complete_rx) = tokio::sync::mpsc::unbounded_channel();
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
                    data_reset,
                    shell_capture,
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
                    shell_capture: shell_capture.clone(),
                    route_settings,
                    composer_attachments: ComposerAttachments::default(),
                };
                let cli_stop = tokio_util::sync::CancellationToken::new();
                shell_capture.start(tokio.handle(), &runtime);
                let cli_server = tokio.spawn({
                    let (runtime, contexts, root, stop) = (
                        runtime.clone(),
                        project_contexts.clone(),
                        root.clone(),
                        cli_stop.clone(),
                    );
                    async move {
                        if let Err(error) = hull_cli::serve_cli(runtime, contexts, root, stop).await {
                            tracing::error!(%error, "CLI socket stopped; the hull command runs standalone");
                        }
                    }
                });
                eprintln!("hull: publishing runtime host");
                if ready_tx
                    .send(Ok((data, data_reset)))
                    .is_err()
                {
                    tokio.block_on(async {
                        stop_cli_server(&cli_stop, cli_server).await;
                        shell_capture.shutdown().await;
                        tracker.close_and_drain().await;
                        let _ = project_contexts.shutdown(ShutdownMode::Drain).await;
                    });
                    return;
                }
                tokio.block_on(async move {
                    let mode = stop_host_and_drain(&tracker, stop_rx, (&cli_stop, cli_server)).await;
                    shell_capture.shutdown().await;
                    let mut mode = mode;
                    loop {
                        let result = project_contexts.shutdown(mode).await.map_err(|error| error.to_string());
                        let retryable = result.is_err();
                        if shutdown_complete_tx.send(result).is_err() {
                            break;
                        }
                        if !retryable {
                            break;
                        }
                        let Some(next) = shutdown_retry_rx.recv().await else { break };
                        mode = next;
                    }
                });
            })
            .map_err(|_| HostStartupIssue::DriverStart)?;
        let (data, data_reset) = ready_rx
            .recv()
            .map_err(|_| HostStartupIssue::DriverStopped)??;
        Ok(Self {
            data,
            root: host_root,
            data_reset,
            stop: Mutex::new(Some(stop_tx)),
            driver: Some(driver),
            shutdown_retry: shutdown_retry_tx,
            shutdown_complete: tokio::sync::Mutex::new(shutdown_complete_rx),
        })
    }

    pub(crate) fn data_reset(&self) -> Option<&str> {
        self.data_reset.as_deref()
    }

    pub fn data(&self) -> RuntimeHostData {
        self.data.clone()
    }

    fn request_stop(&self, mode: ShutdownMode) -> bool {
        let Some(stop) = self
            .stop
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return false;
        };
        let _ = stop.send(mode);
        true
    }

    /// Stops admission and waits for the host driver to drain admitted work.
    ///
    /// This is intentionally separate from GPUI's app-quit hook: native app-quit hooks have a
    /// short platform timeout and cannot safely wait for a provider response.
    pub(crate) async fn shutdown(&self, mode: ShutdownMode) -> Result<(), String> {
        if !self.request_stop(mode) {
            self.shutdown_retry
                .send(mode)
                .map_err(|_| "Runtime driver stopped before retrying shutdown.".to_owned())?;
        }
        self.shutdown_complete
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| "Runtime driver stopped before completing shutdown.".to_owned())?
    }

    #[cfg(test)]
    pub(super) fn shutdown_and_join(&mut self) {
        self.request_stop(ShutdownMode::Drain);
        if let Some(driver) = self.driver.take() {
            let _test_result = driver.join();
        }
    }
}

pub(super) async fn stop_host_and_drain(
    tracker: &ReadTracker,
    stop: oneshot::Receiver<ShutdownMode>,
    (cli_stop, cli_server): (
        &tokio_util::sync::CancellationToken,
        tokio::task::JoinHandle<()>,
    ),
) -> ShutdownMode {
    let mode = stop.await.unwrap_or(ShutdownMode::Drain);
    stop_cli_server(cli_stop, cli_server).await;
    tracker.close_and_drain().await;
    mode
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
        self.request_stop(ShutdownMode::Drain);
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
        hull_runtime::OpenHostRuntimeError::NewerData { found, current } => {
            tracing::error!(
                store_schema = found,
                app_schema = current,
                "Data was written by a newer Hull"
            );
            HostStartupIssue::NewerData
        }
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
    fs::create_dir_all(root).map_err(|_| HostStartupIssue::DataDirectoryUnavailable)?;
    let shell_capture =
        ShellEnvironmentCapture::new(shell_path.to_owned(), inherited_environment, cancellation);
    let open_host = || {
        eprintln!("hull: opening host runtime");
        tokio
            .block_on(open_project_free_host_runtime(
                root,
                shell_capture.state.clone(),
            ))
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
    eprintln!("hull: host runtime opened");
    let runtime = opened.runtime;
    let route_settings = opened.route_settings;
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
    eprintln!("hull: routine scheduler started; recovering pending projects");
    let pending_runtime = runtime.clone();
    let pending_root = root.to_owned();
    tokio.spawn(async move {
        if let Err(error) = pending_runtime
            .open_projects_with_pending_messages(&pending_root)
            .await
        {
            tracing::warn!(%error, "saved project messages could not be recovered");
        }
    });
    Ok(InitializedRuntime {
        runtime,
        project_contexts,
        route_settings,
        data_reset: opened.data_reset,
        shell_capture,
    })
}

fn app_data_dir() -> Result<PathBuf, HostStartupError> {
    let home = std::env::var_os("HOME").ok_or(HostStartupIssue::HomeDirectoryUnavailable)?;
    Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_history_host_when_login_shell_is_unavailable() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("data");
        let shell = directory.path().join("missing-shell");
        let environment = vec![
            ("HOME".into(), directory.path().as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        let mut host = RuntimeHost::start_at(
            root,
            shell,
            environment,
            tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();

        assert!(host.data().terminal_environment().is_err());
        host.shutdown_and_join();
    }

    #[test]
    fn opens_host_while_login_shell_capture_waits() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("data");
        let shell = directory.path().join("login-shell");
        std::fs::write(
            &shell,
            b"#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -i ] && [ \"$3\" = -c ] || exit 9\nwhile [ ! -f \"$HOME/allow-login-shell\" ]; do sleep 1; done\nshift 3\nexec /bin/sh -c \"$1\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        let environment = vec![
            ("HOME".into(), directory.path().as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];

        let mut host = RuntimeHost::start_at(
            root,
            shell,
            environment,
            tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();

        assert!(host.data().terminal_environment().is_err());
        host.shutdown_and_join();
    }

    #[test]
    fn retry_after_shell_repair_updates_the_running_host() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("data");
        let shell = directory.path().join("repaired-login-shell");
        let environment = vec![
            ("HOME".into(), directory.path().as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ];
        let mut host = RuntimeHost::start_at(
            root,
            shell.clone(),
            environment,
            tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();
        let data = host.data();
        let initial = data
            .shell_capture
            .task
            .lock()
            .unwrap()
            .take()
            .expect("startup capture task");
        data.executor.block_on(initial).unwrap();
        assert!(data.shell_capture.state.current().is_none());

        std::fs::write(
            &shell,
            b"#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -i ] && [ \"$3\" = -c ] || exit 9\nshift\nexec /bin/sh -c \"$3\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        data.retry_shell_environment();
        let repaired = data
            .shell_capture
            .task
            .lock()
            .unwrap()
            .take()
            .expect("repaired capture task");
        data.executor.block_on(repaired).unwrap();

        assert!(data.terminal_environment().is_ok());
        host.shutdown_and_join();
    }
}
