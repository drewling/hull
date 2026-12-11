mod diagnostics;
mod host_code_mode;
mod interrupted;
mod live_management;
mod startup_snapshot;

struct PrivateTestRoot {
    _scratch: tempfile::TempDir,
    path: PathBuf,
}

impl PrivateTestRoot {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn private_test_root() -> PrivateTestRoot {
    let scratch = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let path = {
        let path = scratch.path().join("profile");
        hull_store::prepare_data_root(&path).unwrap();
        path
    };
    #[cfg(not(windows))]
    let path = scratch.path().to_path_buf();
    PrivateTestRoot {
        _scratch: scratch,
        path,
    }
}

#[cfg(windows)]
const FIXTURE_PYTHON: &str = "python.exe";
#[cfg(not(windows))]
const FIXTURE_PYTHON: &str = "python3";

use hull_core::{
    ContentBlock, ContentHash, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId,
    ToolOutcome,
};
use hull_mcp::StdioServer;
use hull_providers::{ProviderError, ProviderId, Route, RouteId};
use hull_runtime::{
    McpServerRegistration, ProviderRegistration, Runtime, RuntimeError, ShutdownMode,
    testing::{RecordedRequest, ScriptedProvider, text_turn, tool_turn, with_usage},
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use crate::fixture_shell_environment as shell_environment;

#[cfg(unix)]
#[tokio::test]
async fn replaced_project_root_rejects_mcp_before_server_invocation() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let calls = scratch.path().join("mcp-calls");
    let exit = scratch.path().join("mcp-exit");
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn("call", ECHO, serde_json::json!({"text":"must not run"})),
            text_turn("done"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let project = ProjectId::new();
    let (route, provider_registration, _) = route_and_provider(provider);
    let runtime = Runtime::open_with_mcp_servers(
        scratch.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![stdio_registration(project, &root, &calls, &exit, None)],
        Some(shell_environment(scratch.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task_at_root(&runtime, project, root.clone()).await;
    let generation = generate_command(&runtime, project, task, owner);
    let replace_root = async {
        started.notified().await;
        fs::rename(&root, scratch.path().join("original-project")).unwrap();
        symlink(&outside, &root).unwrap();
        release.notify_one();
        started.notified().await;
        release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(generation, replace_root)
    })
    .await
    .unwrap();
    result.unwrap();
    assert_eq!(
        call_log_lines(&calls),
        0,
        "MCP server must not receive the refused call"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
const PROVIDER_CALL_ID: &str = "qa-mcp-call-1";
const ROUTE: &str = "qa-mcp-route";
const TOOL_TEXT: &str = "fixture round trip";
/// The fixture server's `echo` tool as Hull offers it: `mcp__<server>__<tool>`.
const ECHO: &str = "mcp__fixture__echo";

struct NextRequestObservation {
    saw_tool_schema: bool,
    saw_correlated_success: bool,
    saw_denied_result: bool,
}

/// Proposes an `echo` call on every other request and answers once it sees the result.
fn mcp_provider(call_text: &str) -> Arc<ScriptedProvider> {
    calling_provider(ECHO, call_text)
}

/// Proposes a call to `tool` on every other request and answers once it sees the result.
fn calling_provider(tool: &str, call_text: &str) -> Arc<ScriptedProvider> {
    let call = || {
        with_usage(
            tool_turn(
                PROVIDER_CALL_ID,
                tool,
                serde_json::json!({"text": call_text}),
            ),
            7,
            3,
        )
    };
    let turns = (0..4).flat_map(|_| [call(), text_turn("tool result observed")]);
    Arc::new(ScriptedProvider::new(turns.collect()))
}

/// A provider that never proposes a call.
fn idle_mcp_provider() -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(vec![
        text_turn("no project-scoped tools available"),
        text_turn("tool result observed"),
    ]))
}

/// MCP tools are offered as signatures in the `code_mode` description, not as direct tools.
fn offers_in_code_mode(request: &RecordedRequest, tool: &str) -> bool {
    request.tools.iter().any(|schema| {
        schema.name == "code_mode"
            && schema.schema["description"]
                .as_str()
                .is_some_and(|text| text.contains(&format!("tools[\"{tool}\"]")))
    })
}

fn observe_second_request(provider: &ScriptedProvider) -> NextRequestObservation {
    provider.requests(|requests| {
        let request = &requests[1];
        let blocks = request.messages.iter().flat_map(Message::content);
        let calls = blocks
            .clone()
            .filter_map(|block| match block {
                ContentBlock::ToolCall(call) => Some(call),
                _ => None,
            })
            .collect::<Vec<_>>();
        let results = blocks
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result),
                _ => None,
            })
            .collect::<Vec<_>>();
        NextRequestObservation {
            saw_tool_schema: offers_in_code_mode(request, ECHO),
            saw_correlated_success: calls.iter().any(|call| {
                call.provider_call_id()
                    .is_some_and(|id| id.as_str() == PROVIDER_CALL_ID)
                    && results.iter().any(|result| {
                        result.call_id() == call.id()
                            && matches!(result.outcome(), ToolOutcome::Success { content }
                            if content.iter().any(|block| matches!(block,
                                ContentBlock::Text { text } if text == TOOL_TEXT
                            )))
                    })
            }),
            saw_denied_result: results
                .iter()
                .any(|result| matches!(result.outcome(), ToolOutcome::Denied { .. })),
        }
    })
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py")
}

fn call_log_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .count()
}

fn route_and_provider(provider: Arc<ScriptedProvider>) -> (Route, ProviderRegistration, RouteId) {
    let route_id = RouteId::from(ROUTE);
    let provider_id = ProviderId::from("qa-mcp-scripted-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "qa-model",
        None,
    );
    (
        route,
        ProviderRegistration {
            id: provider_id,
            name: "QA MCP provider".into(),
            adapter: provider,
        },
        route_id,
    )
}

fn auth_hash(label: &[u8]) -> ContentHash {
    ContentHash::sha256(label)
}

async fn create_project_and_task_at_root(
    runtime: &Runtime,
    project: ProjectId,
    root: std::path::PathBuf,
) -> (TaskId, SeatId) {
    fs::create_dir_all(&root).unwrap();
    let task = TaskId::new();
    let owner = SeatId::new();
    runtime
        .create_project(project, "MCP stdio public tools".into(), root)
        .await
        .unwrap();
    runtime
        .create_seat(project, owner, "MCP owner".into(), "implementer".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "exercise MCP through Runtime".into(), owner)
        .await
        .unwrap();
    (task, owner)
}

async fn create_task_for_project(runtime: &Runtime, project: ProjectId) -> (TaskId, SeatId) {
    let task = TaskId::new();
    let owner = SeatId::new();
    runtime
        .create_seat(project, owner, "MCP owner".into(), "implementer".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "exercise MCP session reuse".into(), owner)
        .await
        .unwrap();
    (task, owner)
}

async fn generate_command(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
) -> Result<(), RuntimeError> {
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from(ROUTE),
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "call the discovered echo tool".into(),
                }],
            )],
            None,
        )
        .await
}

fn stdio_registration(
    project: ProjectId,
    root: &Path,
    call_log: &Path,
    exit_marker: &Path,
    exit_notify: Option<&str>,
) -> McpServerRegistration {
    let start_marker = call_log.with_extension("started");
    let mut environment = vec![
        (
            OsString::from("MCP_CALL_LOG"),
            call_log.as_os_str().to_owned(),
        ),
        (
            OsString::from("MCP_START_MARKER"),
            start_marker.as_os_str().to_owned(),
        ),
        (
            OsString::from("MCP_EXIT_MARKER"),
            exit_marker.as_os_str().to_owned(),
        ),
    ];
    if let Some(address) = exit_notify {
        environment.push((OsString::from("MCP_EXIT_NOTIFY"), address.into()));
    }
    let server = StdioServer {
        program: FIXTURE_PYTHON.into(),
        arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
        working_directory: root.to_path_buf(),
        environment,
    };
    McpServerRegistration::stdio(
        project,
        "fixture",
        auth_hash(b"qa credential revision"),
        server,
    )
}

async fn start_http_fixture(
    call_log: &Path,
    call_gate: Option<std::net::SocketAddr>,
    environment: &[(&str, &Path)],
) -> (tokio::process::Child, String) {
    let mut command = Command::new(FIXTURE_PYTHON);
    command
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", call_log)
        .env_remove("MCP_CALL_GATE")
        .envs(environment.iter().copied());
    if let Some(address) = call_gate {
        command.env("MCP_CALL_GATE", address.to_string());
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = tokio::time::timeout(Duration::from_secs(60), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let port: u16 = ready.strip_prefix("READY ").unwrap().parse().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}/mcp");
    (child, endpoint)
}

async fn exercise_successful_transport(
    project: ProjectId,
    registration: McpServerRegistration,
    call_log: &Path,
) {
    let temp = tempfile::tempdir().unwrap();
    let provider = mcp_provider(TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        temp.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
        Some(shell_environment(temp.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) =
        create_project_and_task_at_root(&runtime, project, temp.path().join("project")).await;
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    assert_eq!(
        provider.request_count(),
        2,
        "tool result must be sent in a second provider request"
    );
    let observed = observe_second_request(&provider);
    assert!(
        observed.saw_tool_schema,
        "discovered MCP schema should be offered to provider"
    );
    assert!(
        observed.saw_correlated_success,
        "next request must contain the correlated successful ToolResult"
    );
    assert_eq!(
        call_log_lines(call_log),
        1,
        "fixture must observe exactly one tools/call"
    );
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("Runtime should close MCP transport cleanly");
    drop(runtime);
}

#[tokio::test]
async fn public_runtime_round_trips_tools_over_real_stdio_and_streamable_http() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let stdio_log = root.path().join("stdio-calls.jsonl");
    let exit_marker = root.path().join("stdio-exited");
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_notification.local_addr().unwrap().to_string();
    let stdio_project = ProjectId::new();
    exercise_successful_transport(
        stdio_project,
        stdio_registration(
            stdio_project,
            &project_root,
            &stdio_log,
            &exit_marker,
            Some(&exit_address),
        ),
        &stdio_log,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(60), exit_notification.accept())
        .await
        .expect("Runtime shutdown must close its owned stdio session")
        .expect("fixture should connect its shutdown notification");
    assert!(
        exit_marker.exists(),
        "fixture should write its shutdown marker"
    );

    let http_log = root.path().join("http-calls.jsonl");
    let (mut http_child, endpoint) = start_http_fixture(&http_log, None, &[]).await;
    let http_project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        http_project,
        "fixture",
        auth_hash(b"qa credential revision http"),
        endpoint,
        hull_mcp::HttpHeaders::default(),
    );
    exercise_successful_transport(http_project, registration, &http_log).await;
    http_child.kill().await.unwrap();
    let _test_result = http_child.wait().await;
}
#[tokio::test]
async fn runtime_excludes_foreign_schema_and_denies_forced_call_without_server_invocation() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("calls.jsonl");
    let registered_project = ProjectId::new();
    let run_project = ProjectId::new();
    let exit_marker = root.path().join("exit");
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_notification.local_addr().unwrap().to_string();
    let registration = stdio_registration(
        registered_project,
        &project_root,
        &call_log,
        &exit_marker,
        Some(&exit_address),
    );
    let temp = tempfile::tempdir().unwrap();
    let provider = mcp_provider("denied");
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        temp.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
        Some(shell_environment(temp.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) =
        create_project_and_task_at_root(&runtime, run_project, temp.path().join("run-project"))
            .await;
    let result = generate_command(&runtime, run_project, task, owner).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), exit_notification.accept())
        .await
        .expect("Runtime shutdown should close the denied-path stdio session")
        .expect("fixture should connect its shutdown notification");
    assert!(
        exit_marker.exists(),
        "fixture writes its shutdown marker before notifying"
    );
    assert!(
        result.is_ok(),
        "scope mismatch should be durably returned as a denied ToolResult, got {:?}",
        result.as_ref().err()
    );
    assert_eq!(provider.request_count(), 2);
    assert!(observe_second_request(&provider).saw_denied_result);
    assert!(
        provider.requests(|requests| !offers_in_code_mode(&requests[0], ECHO)),
        "foreign-project tool schema must not be sent to the provider"
    );
    assert_eq!(
        call_log_lines(&call_log),
        0,
        "unauthorized project scope must not reach tools/call"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The project-isolation acceptance journey verifies cross-call routing, per-registration process counts, and teardown together."
)]
// Runtime keeps one session per registration; this proves repeated calls reuse
// those owned sessions without asserting MCP-pool behavior or key coalescing.
async fn identical_tool_names_are_isolated_and_dispatched_by_project() {
    let root = tempfile::tempdir().unwrap();
    let project_a_root = root.path().join("project-a");
    let project_b_root = root.path().join("project-b");
    fs::create_dir_all(&project_a_root).unwrap();
    fs::create_dir_all(&project_b_root).unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let log_a = root.path().join("project-a-calls.jsonl");
    let log_b = root.path().join("project-b-calls.jsonl");
    let exit_a = root.path().join("project-a-exit");
    let exit_b = root.path().join("project-b-exit");
    let start_a = log_a.with_extension("started");
    let start_b = log_b.with_extension("started");
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_notification.local_addr().unwrap().to_string();
    let server_a = stdio_registration(
        project_a,
        &project_a_root,
        &log_a,
        &exit_a,
        Some(&exit_address),
    );
    let server_b = stdio_registration(
        project_b,
        &project_b_root,
        &log_b,
        &exit_b,
        Some(&exit_address),
    );
    let runtime_dir = tempfile::tempdir().unwrap();
    let provider = mcp_provider(TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider);
    let runtime = Runtime::open_with_mcp_servers(
        runtime_dir.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![server_a, server_b],
        Some(shell_environment(runtime_dir.path()).await),
    )
    .await
    .expect("same tool name should be valid in different project scopes");
    let (task_a, owner_a) =
        create_project_and_task_at_root(&runtime, project_a, project_a_root).await;
    let (task_b, owner_b) =
        create_project_and_task_at_root(&runtime, project_b, project_b_root).await;

    generate_command(&runtime, project_a, task_a, owner_a)
        .await
        .unwrap();
    assert_eq!(
        call_log_lines(&log_a),
        1,
        "project A call should reach A's server"
    );
    assert_eq!(
        call_log_lines(&log_b),
        0,
        "project A call must not reach B's server"
    );

    generate_command(&runtime, project_b, task_b, owner_b)
        .await
        .unwrap();
    assert_eq!(
        call_log_lines(&log_a),
        1,
        "project B call must not reach A's server"
    );
    assert_eq!(
        call_log_lines(&log_b),
        1,
        "project B call should reach B's server"
    );

    let (task_a_again, owner_a_again) = create_task_for_project(&runtime, project_a).await;
    generate_command(&runtime, project_a, task_a_again, owner_a_again)
        .await
        .unwrap();
    assert_eq!(call_log_lines(&log_a), 2, "project A reuses its session");
    assert_eq!(
        call_log_lines(&log_b),
        1,
        "repeated project A work must not reach B's server"
    );
    let (retry_task_for_b, retry_owner_for_b) = create_task_for_project(&runtime, project_b).await;
    generate_command(&runtime, project_b, retry_task_for_b, retry_owner_for_b)
        .await
        .unwrap();
    assert_eq!(
        call_log_lines(&log_a),
        2,
        "repeated project B work must not reach A's server"
    );
    assert_eq!(call_log_lines(&log_b), 2, "project B reuses its session");
    assert_eq!(
        call_log_lines(&start_a),
        1,
        "Runtime should start one stdio server for the project A registration key"
    );
    assert_eq!(
        call_log_lines(&start_b),
        1,
        "Runtime should start one stdio server for the project B registration key"
    );

    let pids = [&start_a, &start_b].map(|marker| {
        let pid: u32 = fs::read_to_string(marker).unwrap().trim().parse().unwrap();
        assert!(pid > 1, "fixture must record a child process ID");
        pid
    });
    #[cfg(windows)]
    let processes = pids.map(crate::open_fixture_process);
    drop(runtime);
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(60), exit_notification.accept())
            .await
            .expect("Runtime drop should close each owned stdio session")
            .expect("fixture should connect its shutdown notification");
    }
    for marker in [&exit_a, &exit_b] {
        assert!(
            marker.exists(),
            "fixture writes its shutdown marker before notifying"
        );
    }
    #[cfg(unix)]
    for pid in pids {
        crate::eventually(
            Duration::from_secs(5),
            "fixture process must exit after Runtime drop",
            || {
                !std::process::Command::new("/bin/kill")
                    .args(["-0", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .expect("could not query fixture process")
                    .success()
            },
        )
        .await;
    }
    #[cfg(windows)]
    for process in processes {
        crate::eventually(
            Duration::from_secs(5),
            "fixture process must exit after Runtime drop",
            || crate::fixture_process_has_exited(&process),
        )
        .await;
    }
}

/// A seat reaches its project's MCP server and project tools through `code_mode`, using the same
/// registrations it is offered.
#[tokio::test]
async fn seat_code_mode_runs_project_mcp_and_file_tools() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("note.txt"), "project note").unwrap();
    let calls = scratch.path().join("mcp-calls");
    let exit = scratch.path().join("mcp-exit");
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "code",
            "code_mode",
            serde_json::json!({"code": "const echo = await tools.mcp__fixture__echo({text: 'via code'}); const note = await tools['project.read_file']({path: 'note.txt'}); return JSON.stringify([echo, note, Object.keys(tools)]);"}),
        ),
        text_turn("done"),
    ]));
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        scratch.path(),
        vec![route],
        vec![provider_registration],
        hull_runtime::host_tool_registrations(project, &root, scratch.path()),
        vec![stdio_registration(project, &root, &calls, &exit, None)],
        Some(shell_environment(scratch.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task_at_root(&runtime, project, root).await;
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();

    provider.requests(|requests| {
        assert!(offers_in_code_mode(&requests[0], ECHO));
        let result = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
            .unwrap();
        let ToolOutcome::Success { content } = result else {
            panic!("code mode failed: {result:?}");
        };
        let text = content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert!(text.contains("via code"), "{text}");
        assert!(text.contains("project note"), "{text}");
        // `Object.keys(tools)` lists what code can call, not tools that need a direct call.
        assert!(text.contains(&format!(r#""{ECHO}""#)), "{text}");
        assert!(text.contains(r#""project.read_file""#), "{text}");
        for direct in ["code_mode", "project.ask_user", "project.complete_work"] {
            assert!(!text.contains(&format!(r#""{direct}""#)), "{text}");
        }
    });
    assert_eq!(call_log_lines(&calls), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// #6742: a server that lists its tools but refuses the call (Google Drive without sign-in) used
/// to fail the whole run. The model now gets the failure as the call's result and keeps going.
#[tokio::test]
async fn a_failed_mcp_call_is_returned_to_the_model_and_the_run_continues() {
    let root = tempfile::tempdir().unwrap();
    let http_log = root.path().join("http-calls.jsonl");
    let (mut http_child, endpoint) =
        start_http_fixture(&http_log, None, &[("MCP_EXPIRE_ON_CALL", Path::new("1"))]).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        "fixture",
        auth_hash(b"qa credential revision http"),
        endpoint,
        hull_mcp::HttpHeaders::default(),
    );
    let provider = mcp_provider(TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        root.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) =
        create_project_and_task_at_root(&runtime, project, root.path().join("project")).await;

    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 2, "the run continues after the failed call");
        let failed = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| {
                matches!(block, ContentBlock::ToolResult(result)
                    if matches!(result.outcome(), ToolOutcome::Error { code, message }
                        if code == "mcp_call_failed" && message.contains("cause:") && message.contains("It may still have acted")))
            });
        assert!(failed, "the model sees why the call failed");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    http_child.kill().await.unwrap();
    let _test_result = http_child.wait().await;
}
