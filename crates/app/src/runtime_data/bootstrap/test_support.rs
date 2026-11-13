use super::{
    EventCursor, ProjectRuntimeContexts, ReadTracker, RuntimeHostData, RuntimeProjectData,
};
use hull_core::ProjectId;
use hull_runtime::{AnswerDecisionInput, HostProviderRouteSettings, Runtime, Store};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
use tokio::runtime::Handle;

fn controlled_shell() -> std::io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir()?;
    let shell = directory.path().join("login-shell");
    std::fs::write(
        &shell,
        b"#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\nexec /bin/sh -c \"$3\"\n",
    )?;
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700))?;
    Ok((directory, shell))
}

fn test_environment(root: &std::path::Path) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    vec![
        ("HOME".into(), root.as_os_str().to_owned()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("SHELL".into(), "/bin/sh".into()),
    ]
}

/// Starts a scratch host using a controlled login shell, without reading the developer's shell.
pub(crate) fn start_test_host(root: std::path::PathBuf) -> Result<super::RuntimeHost, String> {
    let (_directory, shell) = controlled_shell().map_err(|error| error.to_string())?;
    let environment = test_environment(&root);
    super::RuntimeHost::start_at(
        root,
        shell,
        environment,
        tokio_util::sync::CancellationToken::new(),
    )
}

pub(crate) fn shutdown_test_host(host: &mut super::RuntimeHost) {
    host.shutdown_and_join();
}

pub(crate) async fn test_shell_environment(
    root: &std::path::Path,
) -> hull_runtime::ShellEnvironment {
    let (_directory, shell) = controlled_shell().expect("controlled shell");
    hull_runtime::capture_login_shell_environment(
        &shell,
        test_environment(root),
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .expect("capture controlled shell environment")
}

/// Creates a real project for tests whose subject is project work, not empty-host startup.
pub(crate) fn create_host_project(host: &super::RuntimeHost) -> RuntimeProjectData {
    use hull_core::{CommandId, ProjectId};

    let data = host.data();
    let data_dir = data
        .project_contexts
        .data_dir()
        .expect("test host data directory");
    let project_root = data_dir.join("test-project");
    std::fs::create_dir_all(&project_root).expect("test project directory");
    let project = ProjectId::new();
    super::tests::block_on_without_tokio(data.submit_project_command(move |runtime| async move {
        runtime
            .create_project(
                CommandId::new(),
                project,
                "Test project".into(),
                project_root,
            )
            .await
    }))
    .expect("explicit test project creation");
    std::fs::write(data_dir.join("project-id"), project.to_string()).expect("saved test selection");
    data.for_project(project, "Test project")
}

pub(crate) fn create_routed_question(
    data: &RuntimeProjectData,
    store: &Store,
) -> AnswerDecisionInput {
    super::decisions::tests::create_routed_question(data, store)
}

pub(crate) fn decision_runtime_fixture() -> (
    tempfile::TempDir,
    Store,
    Runtime,
    tokio::runtime::Runtime,
    RuntimeProjectData,
) {
    use hull_core::{CommandId, ProjectId};

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Test project".into(),
            root.path().to_path_buf(),
        ))
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    (root, store, runtime, executor, data)
}

impl std::ops::DerefMut for RuntimeProjectData {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.host
    }
}

impl RuntimeProjectData {
    pub(crate) fn for_test(
        runtime: Runtime,
        executor: Handle,
        project: ProjectId,
        project_name: impl Into<String>,
    ) -> Self {
        Self {
            host: RuntimeHostData::for_test(
                runtime,
                executor,
                project,
                HostProviderRouteSettings::default(),
            ),
            project,
            project_name: project_name.into(),
            root_recovery_test_gate: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn for_test_with_data_dir(
        runtime: Runtime,
        executor: Handle,
        project: ProjectId,
        project_name: impl Into<String>,
        data_dir: PathBuf,
    ) -> Self {
        let route_settings = HostProviderRouteSettings::default();
        let mut host =
            RuntimeHostData::for_test(runtime.clone(), executor, project, route_settings.clone());
        host.project_contexts = Arc::new(ProjectRuntimeContexts::new(
            data_dir,
            Some(project),
            runtime,
            route_settings,
        ));
        Self {
            host,
            project,
            project_name: project_name.into(),
            root_recovery_test_gate: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn signal_event_page_wait_for_test(&mut self, sender: mpsc::Sender<()>) {
        *self
            .event_page_wait_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    pub(crate) fn observe_event_subscriptions_for_test(
        &self,
        sender: tokio::sync::mpsc::UnboundedSender<EventCursor>,
    ) {
        *self
            .event_subscribed_cursor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    pub(crate) fn fail_next_event_page_for_test(&self) {
        self.fail_next_event_page
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) async fn wait_event_projection_barrier_for_test(&self) {
        let barrier = self
            .event_projection_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((started, release)) = barrier {
            let _test_result = started.send(());
            release.notified().await;
        }
    }

    pub(crate) fn observe_event_apply_for_test(
        &self,
        sender: tokio::sync::mpsc::UnboundedSender<bool>,
    ) {
        *self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sender);
    }

    pub(crate) fn report_event_apply_for_test(&self, applied: bool) {
        if let Some(observer) = self
            .event_apply_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _test_result = observer.send(applied);
        }
    }
}

impl RuntimeHostData {
    pub(crate) fn for_test(
        runtime: Runtime,
        executor: Handle,
        project: ProjectId,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        Self {
            project_contexts: Arc::new(super::project_contexts::test_support::without_data_dir(
                Some(project),
                runtime.clone(),
                route_settings.clone(),
            )),
            runtime,
            executor,
            route_settings,
            event_page_wait_started: Arc::new(Mutex::new(None)),
            event_subscribed_cursor: Arc::new(Mutex::new(None)),
            fail_next_event_page: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            event_projection_barrier: Arc::new(Mutex::new(None)),
            event_apply_result: Arc::new(Mutex::new(None)),
            tracker: Arc::new(ReadTracker::new()),
            user_root: None,
        }
    }
}
