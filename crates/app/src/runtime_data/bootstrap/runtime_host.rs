use super::ProjectRuntimeContexts;
use super::{
    Arc, ComposerAttachments, HostProviderRouteSettings, PathBuf, ProjectId, ReadTracker, Runtime,
    RuntimeHostData, RuntimeProjectData, mpsc, oneshot, open_project_free_host_runtime,
};
use std::{fs, path::Path, thread};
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
                        .send(Err(HostStartupIssue::RuntimePreparation.into()))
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
                    Some(root.clone()),
                    None,
                    runtime.clone(),
                    wake_routes,
                ));
                eprintln!("hull: recovering selected project lead");
                recover_selected_project(&tokio, &runtime, selected_project.as_ref());
                let data = RuntimeHostData {
                    runtime: runtime.clone(),
                    project_contexts: project_contexts.clone(),
                    executor: tokio.handle().clone(),
                    tracker: tracker.clone(),
                    user_root,
                    route_settings,
                    composer_attachments: ComposerAttachments::default(),
                };
                let wake_consumer = tokio.spawn(super::wake_consumer::run(
                    project_contexts.clone(),
                    runtime.clone(),
                    data.route_settings.default_route.clone(),
                    wake_stop_rx,
                ));
                eprintln!("hull: publishing runtime host");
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
            .map_err(|_| HostStartupIssue::DriverStart)?;
        let (data, selected_project, data_reset) = ready_rx
            .recv()
            .map_err(|_| HostStartupIssue::DriverStopped)??;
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
    fs::create_dir_all(root).map_err(|_| HostStartupIssue::DataDirectoryUnavailable)?;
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
    let open_host = || {
        eprintln!("hull: opening host runtime");
        tokio
            .block_on(open_project_free_host_runtime(root, shell_environment))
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
    eprintln!("hull: starting routine scheduler");
    tokio
        .block_on(async { runtime.start_routine_scheduler() })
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

fn app_data_dir() -> Result<PathBuf, HostStartupError> {
    let home = std::env::var_os("HOME").ok_or(HostStartupIssue::HomeDirectoryUnavailable)?;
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
    use hull_runtime::OpenHostRuntimeError;

    #[test]
    fn second_hull_start_distinguishes_busy_coordinator_from_other_store_errors() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir(&data_dir).unwrap();
        let mut first_host = crate::runtime_data::test_support::start_test_host(data_dir.clone())
            .expect("first Hull owns the Store coordinator");
        let Err(error) = crate::runtime_data::test_support::start_test_host(data_dir) else {
            panic!("second Hull startup must fail while the first owns the Store");
        };
        assert_eq!(error.issue, HostStartupIssue::CoordinatorBusy);
        crate::runtime_data::test_support::shutdown_test_host(&mut first_host);
        drop(first_host);

        let sqlite_error = OpenHostRuntimeError::SqliteTooOld {
            source: Box::new(std::io::Error::other("private-version-detail")),
        };
        let error = host_runtime_startup_error(sqlite_error);
        assert_eq!(error.issue, HostStartupIssue::SqliteTooOld);
        assert!(!format!("{error:?}").contains("private-version-detail"));

        let reset_error = OpenHostRuntimeError::DataReset {
            backup: "hull.sqlite.v91.bak".to_owned(),
            source: Box::new(OpenHostRuntimeError::SqliteTooOld {
                source: Box::new(std::io::Error::other("private-version-detail")),
            }),
        };
        let nested = OpenHostRuntimeError::DataReset {
            backup: "outer-backup".into(),
            source: Box::new(reset_error),
        };
        let error = host_runtime_startup_error(nested);
        assert_eq!(error.issue, HostStartupIssue::SqliteTooOld);
        assert_eq!(error.backup.as_deref(), Some("outer-backup"));
        assert!(!format!("{error:?}").contains("private-version-detail"));

        let unknown_store_error = OpenHostRuntimeError::DataUnavailable {
            source: Box::new(std::io::Error::other("/private/data/path")),
        };
        let error = host_runtime_startup_error(unknown_store_error);
        assert_eq!(error.issue, HostStartupIssue::StoreOpen);
        assert!(!format!("{error:?}").contains("/private/data/path"));
    }
}
