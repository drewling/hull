use super::{ProjectRuntimeContexts, ReadTracker, RuntimeHostData, RuntimeProjectData};
use hull_core::ProjectId;
use hull_runtime::{AnswerDecisionInput, HostProviderRouteSettings, Runtime, Store};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::runtime::Handle;

pub(crate) fn scripted_host_runtime(
    root: &std::path::Path,
    provider: Arc<hull_runtime::testing::ScriptedProvider>,
) -> Runtime {
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};
    let id = ProviderId::from("host-wake-test");
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![Route::new(
            RouteId::from("host-wake-test"),
            id.clone(),
            "https://example.invalid",
            "test",
            None,
        )],
        vec![ProviderRegistration {
            id,
            name: "Scripted".into(),
            adapter: provider,
        }],
    )
    .unwrap()
}

pub(crate) fn runtime_with_test_store(root: &std::path::Path) -> (Runtime, Store) {
    let store = Store::open(root.join("away.sqlite3")).expect("fresh Away Store");
    let runtime =
        Runtime::new(store.clone(), root.join("artifacts"), vec![], vec![]).expect("Away Runtime");
    (runtime, store)
}

pub(crate) fn seed_away_decisions(
    store: &Store,
    project: ProjectId,
    seat: hull_core::SeatId,
    count: usize,
) {
    use hull_core::{
        Actor, BlockedWorkContext, DecisionHopState, DecisionOption, DecisionOptionId,
        DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
        DecisionRevision, DecisionRouteHop, DecisionScope, DecisionState, DecisionUrgency, Scope,
        Timestamp,
    };
    use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput};

    for index in 0..count {
        let now = Timestamp::now();
        let decision = hull_core::DecisionId::new();
        let request = DecisionRequest {
            id: decision,
            revision: DecisionRevision::FIRST,
            scope: DecisionScope::Project(Scope::new(project, None, None).expect("project scope")),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                requester: seat,
            },
            route: vec![
                DecisionRouteHop {
                    holder: Actor::Seat(seat),
                    entered_at: now,
                    state: DecisionHopState::Current,
                },
                DecisionRouteHop {
                    holder: Actor::User,
                    entered_at: now,
                    state: DecisionHopState::Waiting,
                },
            ],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Normal,
            blocked: BlockedWorkContext {
                items: Vec::new(),
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: format!("Review release item {index}"),
            response_options: vec![DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "Continue".to_owned(),
                constraints: Vec::new(),
            }],
            evidence: Vec::new(),
            proposal: None,
            review_links: Vec::new(),
        };
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(seat),
                owner: seat,
                request,
            })
            .expect("decision is created");
        store
            .advance_decision_route(AdvanceDecisionRouteInput {
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(seat),
                owner: Some(seat),
                user_override_reason: None,
            })
            .expect("decision is routed to the user");
    }
}

pub(crate) fn host_without_projects(runtime: Runtime, executor: Handle) -> RuntimeHostData {
    let route_settings = HostProviderRouteSettings::default();
    RuntimeHostData {
        project_contexts: Arc::new(super::project_contexts::test_support::without_data_dir(
            None,
            runtime.clone(),
            route_settings.clone(),
        )),
        runtime,
        executor,
        route_settings,
        tracker: Arc::new(ReadTracker::new()),
        user_root: None,
    }
}

pub(crate) fn start_wake_consumer(
    data: &RuntimeHostData,
    route: hull_runtime::RouteId,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let (stop, receiver) = tokio::sync::oneshot::channel();
    let task = data.executor.spawn(super::wake_consumer::run(
        data.project_contexts.clone(),
        data.runtime.clone(),
        Some(route),
        receiver,
    ));
    (stop, task)
}

pub(crate) fn foreground_read_count(data: &RuntimeProjectData) -> usize {
    data.tracker.reads.lock().unwrap().foreground
}

pub(crate) async fn occupy_read_slots(
    data: &RuntimeProjectData,
    window: &gpui::VisualTestContext,
) -> impl Drop + use<> {
    occupy_tracker_slots(&data.tracker, window).await
}

pub(crate) async fn occupy_host_read_slots(
    data: &RuntimeHostData,
    window: &gpui::VisualTestContext,
) -> impl Drop + use<> {
    occupy_tracker_slots(&data.tracker, window).await
}

async fn occupy_tracker_slots(
    tracker: &Arc<ReadTracker>,
    window: &gpui::VisualTestContext,
) -> impl Drop + use<> {
    let acquire = async {
        let mut guards = Vec::new();
        for _ in 0..super::MAX_ACTIVE_READS {
            guards.push(
                tracker
                    .begin_when_available()
                    .await
                    .expect("read tracker is open"),
            );
        }
        guards
    };
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    match futures_util::future::select(Box::pin(acquire), Box::pin(timeout)).await {
        futures_util::future::Either::Left((guards, _)) => guards,
        futures_util::future::Either::Right(_) => panic!("read slots did not become available"),
    }
}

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
pub(crate) fn start_test_host(
    root: std::path::PathBuf,
) -> Result<super::RuntimeHost, super::HostStartupError> {
    let (_directory, shell) =
        controlled_shell().map_err(|_| super::HostStartupIssue::LoginShellUnknown)?;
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
    use hull_core::ProjectId;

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
            .create_project(project, "Test project".into(), project_root)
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
    use hull_core::ProjectId;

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
        .block_on(runtime.create_project(project, "Test project".into(), root.path().to_path_buf()))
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
            tracker: Arc::new(ReadTracker::new()),
            user_root: None,
        }
    }
}

struct ContinuationConflictFixture {
    _root: tempfile::TempDir,
    store: Store,
    runtime: Runtime,
    executor: tokio::runtime::Runtime,
    context: hull_runtime::DecisionReadContext,
    project: hull_core::ProjectId,
    seat: hull_core::SeatId,
    task: hull_core::TaskId,
}

impl ContinuationConflictFixture {
    fn new() -> Self {
        use hull_core::ProjectId;
        use hull_runtime::DecisionReadContext;

        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("hull.sqlite")).unwrap();
        let runtime =
            Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (project, seat, task) = (
            ProjectId::new(),
            hull_core::SeatId::new(),
            hull_core::TaskId::new(),
        );
        let fixture = Self {
            _root: root,
            store,
            runtime,
            executor,
            context: DecisionReadContext::for_local_user(vec![project]).unwrap(),
            project,
            seat,
            task,
        };
        fixture.create_completed_task();
        fixture
    }

    #[expect(
        clippy::too_many_lines,
        reason = "The fixture spells out the related create, run, and completion records for continuation conflict tests."
    )]
    fn create_completed_task(&self) {
        use hull_core::{
            ArtifactRef, AttemptId, ContentHash, CreateWorkInput, ProjectRelativePath, RunId,
            RunState, RunTarget, Scope, WORK_OUTCOME_EVIDENCE_PAGE_SIZE,
        };
        use hull_runtime::NewRun;

        let run = RunId::new();
        self.executor
            .block_on(self.runtime.create_project(
                self.project,
                "Continuation conflict test".into(),
                self._root.path().to_path_buf(),
            ))
            .unwrap();
        self.executor
            .block_on(self.runtime.create_seat(
                self.project,
                self.seat,
                "Worker".into(),
                "worker".into(),
            ))
            .unwrap();
        self.executor
            .block_on(self.runtime.create_work(CreateWorkInput {
                task: self.task,
                scope: Scope::of_project(self.project),
                title: "Current title".into(),
                outcome: "Initial work".into(),
                done_condition: "Record the result".into(),
                owner: self.seat,
                source_revision: None,
            }))
            .unwrap();
        self.store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project {
                    project: self.project,
                    task: self.task,
                },
                seat: self.seat,
                route_id: "test-route".into(),
                model: "test-model".into(),
            })
            .unwrap();
        let evidence = (0..=WORK_OUTCOME_EVIDENCE_PAGE_SIZE)
            .map(|index| ArtifactRef {
                path: ProjectRelativePath::new(format!("{}/evidence-{index}.txt", self.project))
                    .unwrap(),
                content_hash: ContentHash::sha256(format!("evidence {index}").as_bytes()),
                media_type: Some("text/plain".into()),
                integrity_commitment: None,
            })
            .collect();
        self.store
            .declare_work_completed(
                self.task,
                run,
                AttemptId::FIRST,
                self.seat,
                "Recorded work".into(),
                evidence,
            )
            .unwrap();
        self.store
            .finish_run(run, RunState::Completed, self.seat, None)
            .unwrap();
    }

    fn stale_title_error(&self) -> super::ProjectLoadError {
        use hull_core::ProjectTaskTitleCursor;

        let page = self
            .executor
            .block_on(self.runtime.project_task_title_page_for_user(
                &self.context,
                self.project,
                self.task,
                None,
            ))
            .unwrap();
        let cursor = ProjectTaskTitleCursor {
            project: self.project,
            task: self.task,
            task_revision: page.task_revision.saturating_add(1),
            byte_offset: 0,
        };
        match self
            .executor
            .block_on(self.runtime.project_task_title_page_for_user(
                &self.context,
                self.project,
                self.task,
                Some(cursor),
            )) {
            Err(error) => super::ProjectLoadError::from(error),
            Ok(_) => panic!("stale title continuation must conflict"),
        }
    }

    fn stale_outcome_error(&self) -> super::ProjectLoadError {
        let page = self
            .executor
            .block_on(self.runtime.work_outcome_page_for_user(
                &self.context,
                self.project,
                self.task,
                None,
            ))
            .unwrap()
            .expect("the fixture has a canonical completion");
        let mut cursor = page
            .next_cursor
            .expect("the fixture outcome has another page");
        cursor.outcome_revision = cursor.outcome_revision.saturating_add(1);
        match self
            .executor
            .block_on(self.runtime.work_outcome_page_for_user(
                &self.context,
                self.project,
                self.task,
                Some(cursor),
            )) {
            Err(error) => super::ProjectLoadError::from(error),
            Ok(_) => panic!("stale outcome continuation must conflict"),
        }
    }
}

pub(crate) fn stale_continuation_conflicts() -> (super::ProjectLoadError, super::ProjectLoadError) {
    use hull_runtime::ShutdownMode;

    let fixture = ContinuationConflictFixture::new();
    let title_error = fixture.stale_title_error();
    let outcome_error = fixture.stale_outcome_error();
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    (title_error, outcome_error)
}
