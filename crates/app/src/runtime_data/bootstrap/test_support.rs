use super::{
    ComposerAttachments, ProjectRuntimeContexts, ReadTracker, RuntimeHostData, RuntimeProjectData,
};
use hull_core::ProjectId;
use hull_runtime::{AnswerDecisionInput, HostProviderRouteSettings, Runtime};
use std::{path::PathBuf, sync::Arc};
use tokio::runtime::Handle;

pub(crate) fn read_provider_request(socket: &mut std::net::TcpStream) -> serde_json::Value {
    use std::io::Read as _;
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let count = socket.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "provider request ended early");
        bytes.extend_from_slice(&buffer[..count]);
        let request = String::from_utf8_lossy(&bytes);
        if let Some((head, body)) = request.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0);
            if body.len() >= length {
                return serde_json::from_str(body).unwrap();
            }
        }
    }
}

#[test]
fn provider_request_reader_waits_for_split_bodies_and_rejects_early_close() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        assert_eq!(
            read_provider_request(&mut socket),
            serde_json::json!({"ok": true})
        );
        let (mut socket, _) = listener.accept().unwrap();
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                read_provider_request(&mut socket)
            }))
            .is_err()
        );
    });
    let mut first = std::net::TcpStream::connect(address).unwrap();
    use std::io::Write as _;
    first
        .write_all(b"POST / HTTP/1.1\r\nContent-Length: 11\r\n\r\n{\"ok\"")
        .unwrap();
    first.write_all(b":true}").unwrap();
    drop(first);
    let mut second = std::net::TcpStream::connect(address).unwrap();
    second
        .write_all(b"POST / HTTP/1.1\r\nContent-Length: 11\r\n\r\n{\"ok\"")
        .unwrap();
    drop(second);
    server.join().unwrap();
}

/// A loopback chat provider, written into `root` as the default route, that answers `connections`
/// requests. Call each reply to finish it or drop it after cancellation.
/// A request that mentions `forbidden` fails the test.
pub(crate) fn gated_provider(
    root: &std::path::Path,
    connections: usize,
    forbidden: Option<&'static str>,
) -> (
    std::sync::mpsc::Receiver<impl FnOnce()>,
    std::thread::JoinHandle<()>,
) {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let (requested, request_seen) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        for _ in 0..connections {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_provider_request(&mut socket);
            if let Some(forbidden) = forbidden {
                assert!(!request.to_string().contains(forbidden));
            }
            let reply = move || {
                let body = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            };
            requested.send(reply).unwrap();
        }
    });
    (request_seen, server)
}

/// Only projects under test need existing directories. List-only rows can have offline roots.
pub(crate) fn seed_project_list(
    root: &tempfile::TempDir,
    projects: impl IntoIterator<Item = (ProjectId, String)>,
) {
    let directory = root.path().canonicalize().unwrap();
    let rows: Vec<_> = projects
        .into_iter()
        .map(|(id, name)| (id, name, directory.join(id.to_string())))
        .collect();
    let projects: Vec<_> = rows
        .iter()
        .map(|(id, name, path)| (*id, name.as_str(), path.as_path()))
        .collect();
    hull_runtime::testing::seed_inbox_questions(root, &projects, &[], []).unwrap();
}

pub(crate) async fn scripted_host_runtime(
    root: &std::path::Path,
    provider: Arc<hull_runtime::testing::ScriptedProvider>,
) -> Runtime {
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};
    let id = ProviderId::from("host-wake-test");
    Runtime::open_with_providers(
        root,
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
    .await
    .unwrap()
}

pub(crate) fn host_without_projects(runtime: Runtime, executor: Handle) -> RuntimeHostData {
    let route_settings = HostProviderRouteSettings::default();
    RuntimeHostData {
        project_contexts: Arc::new(ProjectRuntimeContexts::new(None, runtime.clone())),
        runtime,
        executor,
        route_settings,
        tracker: Arc::new(ReadTracker::new()),
        shell_capture: finished_shell_capture(),
        composer_attachments: ComposerAttachments::default(),
        composer_drafts: Default::default(),
    }
}

pub(crate) fn start_wake_scheduler(data: &RuntimeHostData, route: hull_runtime::RouteId) {
    let _enter = data.executor.enter();
    data.runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    data.runtime
        .start_routine_scheduler(Some(&data.project_contexts))
        .unwrap();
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
    let directory = tempfile::tempdir()?;
    let shell = controlled_shell_at(directory.path())?;
    Ok((directory, shell))
}

fn controlled_shell_at(directory: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(directory)?;
    let shell = directory.join(".hull-test-login-shell");
    std::fs::write(
        &shell,
        b"#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -i ] && [ \"$3\" = -c ] || exit 9\nshift\nexec /bin/sh -c \"$3\"\n",
    )?;
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700))?;
    Ok(shell)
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
    let shell =
        controlled_shell_at(&root).map_err(|_| super::HostStartupIssue::LoginShellUnknown)?;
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

pub(crate) fn routed_question_runtime_fixture() -> (
    tempfile::TempDir,
    Runtime,
    tokio::runtime::Runtime,
    RuntimeProjectData,
) {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let provider = routed_question_provider();
    let runtime = executor.block_on(scripted_host_runtime(root.path(), provider));
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(project, "Test project".into(), root.path().to_owned()))
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    (root, runtime, executor, data)
}

pub(crate) fn routed_question_provider() -> Arc<hull_runtime::testing::ScriptedProvider> {
    use hull_runtime::testing::{ScriptedProvider, tool_calls_turn};
    Arc::new(ScriptedProvider::new(Vec::new()).with_responder(|turn, _| {
        tool_calls_turn(&[(
            &format!("fixture-question-{turn}"),
            "project.ask_user",
            serde_json::json!({"question": "Choose a route", "options": ["Keep", "Change"]}),
        )])
    }))
}

#[expect(
    clippy::too_many_lines,
    reason = "Exercises work admission and asks and reads a real routed question through Runtime."
)]
pub(crate) fn ask_routed_question(data: &RuntimeProjectData) -> AnswerDecisionInput {
    use hull_core::{CreateWorkInput, Message, Role, RunId, Scope, SeatId, TaskId};
    use hull_runtime::{DecisionInboxFilter, DecisionReadContext, RouteId, SeatMessageExecution};
    let project = data.project();
    let runtime = data.runtime.clone();
    let setup = data.executor.spawn(async move {
        let seat = SeatId::new();
        let task = TaskId::new();
        let scope = Scope::of_project(project);
        runtime
            .create_seat(project, seat, "Requester".into(), "worker".into())
            .await
            .unwrap();
        let messages = vec![Message::from_text(Role::User, "Choose a route")];
        runtime
            .create_work(CreateWorkInput {
                task,
                scope,
                title: "Choose a route".into(),
                outcome: "Continue work".into(),
                done_condition: Some("Answer received".into()),
                owner: seat,
                input: messages.clone(),
            })
            .await
            .unwrap();
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((scope, task)),
                    route: RouteId::from("host-wake-test"),
                    max_output_tokens: None,
                },
                messages,
                None,
            )
            .await
            .unwrap();
        let context = DecisionReadContext::for_local_user_including_host(vec![project]);
        let mut after = None;
        let request = loop {
            let page = runtime
                .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, after, 100)
                .await
                .unwrap();
            if let Some(snapshot) = page
                .decisions
                .into_iter()
                .find(|snapshot| snapshot.request.origin.task == Some(task))
            {
                break snapshot.request;
            }
            after = Some(
                page.next_after_id
                    .expect("the work's question is in the Inbox"),
            );
        };
        let (_, mut input) = crate::decisions::test_support::fixture();
        input.answer.decision = request.id;
        input.continuation_wake = Some(hull_core::WakeId::new());
        input.answer.selected_option = request
            .response_options
            .into_iter()
            .find(|option| option.label == "Keep")
            .unwrap()
            .id;
        input
    });
    super::tests::block_on_without_tokio(setup).unwrap()
}

pub(crate) fn local_project_fixture() -> (
    tempfile::TempDir,
    Runtime,
    tokio::runtime::Runtime,
    RuntimeProjectData,
) {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let project = ProjectId::new();
    let runtime = executor.block_on(async {
        let runtime = Runtime::open_local(root.path()).await.unwrap();
        runtime
            .create_project(project, "Test project".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
    });
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    (root, runtime, executor, data)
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
                HostProviderRouteSettings::default(),
            ),
            project,
            project_name: project_name.into(),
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
        let mut host = RuntimeHostData::for_test(runtime.clone(), executor, route_settings.clone());
        host.shell_capture
            .state
            .replace(host.executor.block_on(test_shell_environment(&data_dir)));
        host.project_contexts = Arc::new(ProjectRuntimeContexts::new(Some(data_dir), runtime));
        Self {
            host,
            project,
            project_name: project_name.into(),
        }
    }
}

impl RuntimeHostData {
    pub(crate) fn for_test(
        runtime: Runtime,
        executor: Handle,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        Self {
            project_contexts: Arc::new(ProjectRuntimeContexts::new(None, runtime.clone())),
            runtime,
            executor,
            route_settings,
            tracker: Arc::new(ReadTracker::new()),
            composer_attachments: ComposerAttachments::default(),
            composer_drafts: Default::default(),
            shell_capture: finished_shell_capture(),
        }
    }
}

struct ContinuationConflictFixture {
    _root: tempfile::TempDir,
    runtime: Runtime,
    executor: tokio::runtime::Runtime,
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
}

impl ContinuationConflictFixture {
    fn new() -> Self {
        use hull_core::ProjectId;

        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (project, seat, task) = (
            ProjectId::new(),
            hull_core::SeatId::new(),
            hull_core::TaskId::new(),
        );
        let runtime = executor.block_on(Self::create_completed_task(
            root.path(),
            project,
            seat,
            task,
        ));
        Self {
            _root: root,
            runtime,
            executor,
            project,
            task,
        }
    }

    async fn create_completed_task(
        root: &std::path::Path,
        project: ProjectId,
        seat: hull_core::SeatId,
        task: hull_core::TaskId,
    ) -> Runtime {
        use hull_core::{
            ArtifactRef, AttemptId, ContentHash, CreateWorkInput, Message, ProjectRelativePath,
            Role, RunId, RunTarget, Scope, WORK_OUTCOME_EVIDENCE_PAGE_SIZE,
        };
        use hull_runtime::testing::ScriptedProvider;
        use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};
        use hull_store::{NewRun, Store};

        let artifacts = root.join("artifacts");
        std::fs::create_dir_all(artifacts.join(project.to_string())).unwrap();
        let evidence: Vec<_> = (0..=WORK_OUTCOME_EVIDENCE_PAGE_SIZE)
            .map(|index| {
                let path =
                    ProjectRelativePath::new(format!("{project}/evidence-{index}.txt")).unwrap();
                let text = format!("evidence {index}");
                std::fs::write(artifacts.join(path.as_str()), &text).unwrap();
                ArtifactRef {
                    path,
                    content_hash: ContentHash::sha256(text.as_bytes()),
                    media_type: Some("text/plain".into()),
                }
            })
            .collect();
        let route = RouteId::from("continuation-conflict");
        let provider_id = ProviderId::from("continuation-conflict");
        let runtime = Runtime::open_with_tools(
            root,
            vec![Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id.clone(),
                name: "Continuation conflict fixture".into(),
                adapter: Arc::new(ScriptedProvider::new(vec![])),
            }],
            Vec::new(),
            None,
        )
        .await
        .unwrap();
        runtime
            .create_project(
                project,
                "Continuation conflict test".into(),
                root.to_owned(),
            )
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        let scope = Scope::of_project(project);
        let message = Message::from_text(Role::User, "Record the result");
        runtime
            .create_work(CreateWorkInput {
                task,
                scope,
                title: "Current title".into(),
                outcome: "Initial work".into(),
                done_condition: Some("Record the result".into()),
                owner: seat,
                input: vec![message.clone()],
            })
            .await
            .unwrap();
        runtime
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
        drop(runtime);
        // This fixture exercises app continuation paging. Seed its historical multi-evidence
        // completion through the Store boundary now that ordinary final answers own completion.
        let store = Store::open(root.join("hull.sqlite")).unwrap();
        let run = NewRun {
            id: RunId::new(),
            target: RunTarget::Project { project, task },
            seat,
            route_id: "continuation-conflict".into(),
            model: "fixture".into(),
        };
        store.begin_run(&run).unwrap();
        store
            .finish_run_completing_work(
                run.id,
                seat,
                AttemptId::FIRST,
                task,
                "Recorded work".into(),
                &evidence,
                None,
            )
            .unwrap();
        drop(store);
        Runtime::open_with_tools(
            root,
            vec![Route::new(
                route,
                provider_id.clone(),
                "https://example.invalid",
                "fixture",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Continuation conflict fixture".into(),
                adapter: Arc::new(ScriptedProvider::new(vec![])),
            }],
            Vec::new(),
            None,
        )
        .await
        .unwrap()
    }

    fn stale_outcome_error(&self) -> super::ProjectLoadError {
        let page = self
            .executor
            .block_on(
                self.runtime
                    .work_outcome_page(self.project, self.task, None),
            )
            .unwrap()
            .expect("the fixture has a canonical completion");
        let mut cursor = page
            .next_cursor
            .expect("the fixture outcome has another page");
        cursor.outcome_revision = cursor.outcome_revision.saturating_add(1);
        match self.executor.block_on(self.runtime.work_outcome_page(
            self.project,
            self.task,
            Some(cursor),
        )) {
            Err(error) => super::ProjectLoadError::from(error),
            Ok(_) => panic!("stale outcome continuation must conflict"),
        }
    }
}

pub(crate) fn stale_outcome_conflict() -> super::ProjectLoadError {
    use hull_runtime::ShutdownMode;

    let fixture = ContinuationConflictFixture::new();
    let outcome_error = fixture.stale_outcome_error();
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    outcome_error
}

/// A capture that already finished without an environment, as after a failed login shell.
fn finished_shell_capture() -> super::runtime_host::ShellEnvironmentCapture {
    let capture = super::runtime_host::ShellEnvironmentCapture::new(
        PathBuf::from("/bin/false"),
        Vec::new(),
        tokio_util::sync::CancellationToken::new(),
    );
    capture.state.capture_finished();
    capture
}
