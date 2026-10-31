use super::wake_consumer::runtime_diagnostics::{Severity, report_runtime_error};
use super::{
    Arc, HostProviderRouteSettings, Mutex, Notify, PathBuf, ProjectId, ReadTracker, Reads, Runtime,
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
    stop: Option<oneshot::Sender<()>>,
    driver: Option<thread::JoinHandle<()>>,
}

struct InitializedRuntime {
    runtime: Runtime,
    route_settings: HostProviderRouteSettings,
    selected_project: Option<(ProjectId, String)>,
    legacy_rootless_project: Option<(ProjectId, PathBuf)>,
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
        Self::start_at_with_legacy_fallback(root, std::env::current_dir().ok())
    }

    fn start_at_with_legacy_fallback(
        root: PathBuf,
        legacy_fallback_root: Option<PathBuf>,
    ) -> Result<Self, String> {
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
                let InitializedRuntime {
                    runtime,
                    route_settings,
                    selected_project,
                    legacy_rootless_project,
                } = match initialize_runtime(&tokio, &root, legacy_fallback_root.as_deref()) {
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
                let wake_routes = route_settings.clone();
                let project_contexts = Arc::new(ProjectRuntimeContexts::new(
                    root.clone(),
                    None,
                    legacy_rootless_project,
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
                    format!("hull-app-{}-{}", std::process::id(), Uuid::new_v4()),
                    stop_rx,
                ));
                if ready_tx.send(Ok((data, selected_project))).is_err() {
                    tokio.block_on(async {
                        let _ = wake_consumer.await;
                        project_contexts.shutdown().await;
                    });
                    return;
                }
                tokio.block_on(async move {
                    if let Err(error) = wake_consumer.await {
                        tracing::error!(%error, "app wake consumer stopped unexpectedly");
                    }
                    tracker.close_and_drain().await;
                    project_contexts.shutdown().await;
                });
            })
            .map_err(|_| "Runtime driver thread could not start".to_owned())?;
        let (data, selected_project) = ready_rx
            .recv()
            .map_err(|_| "Runtime driver stopped during startup".to_owned())??;
        Ok(Self {
            data,
            selected_project,
            root: host_root,
            stop: Some(stop_tx),
            driver: Some(driver),
        })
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
    legacy_fallback_root: Option<&Path>,
) -> Result<InitializedRuntime, String> {
    fs::create_dir_all(root).map_err(|_| "App data directory is unavailable".to_owned())?;
    let opened = tokio
        .block_on(open_project_free_host_runtime(root))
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
    // A saved selection is optional UI state, not authority to create a project. An unavailable
    // selection must not prevent access to the host conversation or provider settings.
    let saved_project = load_saved_project_id(root);
    let saved_selection_present = saved_project.is_some();
    let mut legacy_rootless_project = None;
    let selected_project = saved_project.and_then(|project| {
        match tokio.block_on(runtime.project_roster(project, 1)) {
            Ok(roster) => {
                if roster.project.root.is_none() {
                    legacy_rootless_project =
                        legacy_fallback_root.map(|fallback| (project, fallback.to_path_buf()));
                }
                Some((project, roster.project.name))
            }
            Err(hull_runtime::RuntimeError::Store(hull_runtime::StoreError::ProjectNotFound)) => {
                None
            }
            Err(error) => {
                report_runtime_error(
                    Severity::Warning,
                    Some(project),
                    "restore_saved_project_selection",
                    &error,
                );
                None
            }
        }
    });
    let selection_resolution = match (saved_selection_present, selected_project.is_some()) {
        (false, _) => "none",
        (true, true) => "restored",
        (true, false) => "unavailable",
    };
    tracing::info!(
        saved_selection_present,
        selected_project_restored = selected_project.is_some(),
        selection_resolution,
        "runtime host project selection resolved"
    );
    tokio
        .block_on(async { runtime.start_routine_scheduler() })
        .map_err(|_| "Hull routine scheduler could not start".to_owned())?;
    Ok(InitializedRuntime {
        runtime,
        route_settings,
        selected_project,
        legacy_rootless_project,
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
    tokio.block_on(reconcile_selected_project(
        runtime,
        project_contexts,
        project,
    ));
}

pub(super) async fn reconcile_selected_project(
    runtime: &Runtime,
    project_contexts: &ProjectRuntimeContexts,
    project: ProjectId,
) {
    if let Err(error) = runtime.reconcile_startup(project, 10_000).await {
        project_contexts
            .record_reconciliation(project, Some(ProjectRecoveryIssue::StartupRecoveryPaused))
            .await;
        tracing::warn!(%project, %error, "startup recovery is paused; project remains readable");
        report_runtime_error(
            Severity::Warning,
            Some(project),
            "startup_reconciliation",
            &error,
        );
        return;
    }
    project_contexts.record_reconciliation(project, None).await;
    if let Err(error) = runtime.ensure_default_project_lead(project).await {
        tracing::warn!(%project, %error, "lead team management is unavailable; ordinary project work remains available");
        report_runtime_error(
            Severity::Warning,
            Some(project),
            "startup_default_lead",
            &error,
        );
    }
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
mod test_support {
    use super::*;

    impl RuntimeHost {
        pub(crate) fn with_test_executor(
            root: PathBuf,
            executor: tokio::runtime::Handle,
        ) -> Result<Arc<Self>, String> {
            let mut host = Self::start_at(root)?;
            // GPUI requires UI-facing completion wakes on its deterministic test thread.
            // Startup and shutdown still use the real host driver.
            host.data.executor = executor;
            Ok(Arc::new(host))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CommandId, ProjectSelection};
    use super::*;
    use hull_runtime::{RuntimeCommand, ShutdownMode};

    #[test]
    fn saved_rootless_project_uses_working_directory_without_rewriting_store() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let working_directory = temp.path().join("working-directory");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&working_directory).unwrap();
        let project = ProjectId::new();
        let setup_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let opened = setup_runtime
            .block_on(open_project_free_host_runtime(&data_dir))
            .unwrap();
        setup_runtime
            .block_on(opened.runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Legacy project".to_owned(),
                root: None,
            }))
            .unwrap();
        setup_runtime
            .block_on(opened.runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        drop(opened);
        fs::write(data_dir.join("project-id"), project.to_string()).unwrap();

        let mut host =
            RuntimeHost::start_at_with_legacy_fallback(data_dir, Some(working_directory.clone()))
                .expect("saved rootless project remains readable");
        let selected = host
            .selected_project_data()
            .expect("saved project selection is restored");
        setup_runtime.block_on(async {
            selected
                .ensure_project_context()
                .await
                .expect("legacy working-directory fallback opens the project context");
            let outcome = selected
                .load_project_home(ProjectSelection::new(project, CommandId::new()))
                .await;
            assert!(outcome.roster.is_ok());
            assert_eq!(outcome.recovery_issue, None);

            let roster = selected.runtime.project_roster(project, 1).await.unwrap();
            assert_eq!(roster.project.root, None);
        });
        drop(selected);
        host.shutdown_and_join();
    }
}
