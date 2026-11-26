mod diagnostics;
mod interrupted;
mod live_management;
mod startup_snapshot;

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
use hull_store::Store;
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

async fn shell_environment(root: &Path) -> hull_runtime::ShellEnvironment {
    hull_runtime::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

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
            tool_turn("call", "echo", serde_json::json!({"text":"must not run"})),
            text_turn("done"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let project = ProjectId::new();
    let (route, provider_registration, _) = route_and_provider(provider);
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(scratch.path().join("store.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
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

#[tokio::test]
async fn code_mode_invokes_the_existing_mcp_session() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    let calls = scratch.path().join("mcp-calls");
    let exit = scratch.path().join("mcp-exit");
    let feedback = r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"nested hook feedback"}}"#;
    fs::write(root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks": {
            "PreToolUse": [{"matcher":"echo", "hooks":[{"type":"command", "command":"grep -q forbidden && exit 2; exit 0"}]}],
            "PostToolUse": [{"matcher":"echo", "hooks":[{"type":"command", "command":format!("printf '%s' '{feedback}'")}]}]
        }
    })).unwrap()).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "code",
            "code_mode",
            serde_json::json!({"code":"text(await tools.echo({text: 'nested MCP'})); text(await tools.echo({text: 'forbidden'}));"}),
        ),
        text_turn("done"),
    ]));
    let project = ProjectId::new();
    let (route, registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(scratch.path().join("store.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        vec![route],
        vec![registration],
        vec![],
        vec![stdio_registration(project, &root, &calls, &exit, None)],
        Some(shell_environment(scratch.path()).await),
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task_at_root(&runtime, project, root).await;
    runtime
        .register_host_project_context(scratch.path(), project)
        .await
        .unwrap();
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    assert_eq!(call_log_lines(&calls), 1);
    provider.requests(|requests| {
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| matches!(block,
            ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("nested MCP"))))
        )));
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::Text { text } if text.contains("nested hook feedback"))));
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("denied")))))));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

const PROVIDER_CALL_ID: &str = "qa-mcp-call-1";
const ROUTE: &str = "qa-mcp-route";
const TOOL_TEXT: &str = "fixture round trip";

struct NextRequestObservation {
    saw_tool_schema: bool,
    schema_pattern: Option<String>,
    saw_correlated_success: bool,
    saw_denied_result: bool,
}

/// Proposes an `echo` call on every other request and answers once it sees the result.
fn mcp_provider(call_text: &str) -> Arc<ScriptedProvider> {
    let call = || {
        with_usage(
            tool_turn(
                PROVIDER_CALL_ID,
                "echo",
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

fn tool_names(request: &RecordedRequest) -> Vec<&str> {
    request
        .tools
        .iter()
        .map(|schema| schema.name.as_str())
        .collect()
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
            saw_tool_schema: tool_names(request).contains(&"echo"),
            schema_pattern: request
                .tools
                .iter()
                .find(|schema| schema.name == "echo")
                .and_then(|schema| schema.schema["properties"]["text"]["pattern"].as_str())
                .map(str::to_owned),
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
        program: "python3".into(),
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
) -> (tokio::process::Child, String) {
    let mut command = Command::new("python3");
    command
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", call_log)
        .env_remove("MCP_CALL_GATE");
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
    let store = Store::open(temp.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_mcp_servers(
        store,
        temp.path().join("artifacts"),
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
    assert_eq!(
        observed.schema_pattern.as_deref(),
        Some("^fixture.*$"),
        "MCP schemas should retain keywords beyond the host-tool subset"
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
    let (mut http_child, endpoint) = start_http_fixture(&http_log, None).await;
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
async fn project_registration_reports_skipped_servers_and_closes_healthy_mcp_on_shutdown() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let data_dir = root.path().join("data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    let exit_marker = root.path().join("project-host-exited");
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_notification.local_addr().unwrap().to_string();
    let config = serde_json::json!({
        "mcpServers": {
            "broken": {"command": root.path().join("missing-server")},
            "invalid": 42,
            "z-collision": {
                "command": "python3",
                "args": [fixture().to_string_lossy(), "stdio"]
            },
            "fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [fixture().to_string_lossy(), "stdio"],
                "env": {
                    "MCP_EXIT_MARKER": exit_marker.to_string_lossy(),
                    "MCP_EXIT_NOTIFY": exit_address,
                }
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let project = ProjectId::new();
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some(shell_environment(root.path()).await),
    )
    .unwrap();
    runtime
        .create_project(
            project,
            "Project MCP count proof".into(),
            project_root.clone(),
        )
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();
    let failures = runtime.project_mcp_failures(project).unwrap();
    assert_eq!(failures.len(), 3);
    for server in ["broken", "invalid", "z-collision"] {
        assert!(
            failures
                .iter()
                .any(|failure| failure.server == server && !failure.reason.is_empty())
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), exit_notification.accept())
        .await
        .expect("Runtime shutdown must close its owned project MCP session")
        .expect("fixture should connect its shutdown notification");
    assert!(
        exit_marker.exists(),
        "fixture should write its shutdown marker before notifying"
    );
}

#[tokio::test]
async fn public_runtime_keeps_healthy_mcp_tools_when_another_server_cannot_start() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let registration = McpServerRegistration::stdio(
        project,
        "broken",
        auth_hash(b"qa missing-server credential revision"),
        StdioServer {
            program: root.path().join("missing-mcp-server"),
            arguments: Vec::new(),
            working_directory: project_root.clone(),
            environment: Vec::new(),
        },
    );

    let invalid_tool = McpServerRegistration::stdio(
        project,
        "invalid-tool",
        auth_hash(b"invalid tool"),
        StdioServer {
            program: "python3".into(),
            arguments: vec![fixture().into_os_string(), "stdio".into()],
            working_directory: project_root.clone(),
            environment: vec![
                ("MCP_TOOL_NAME".into(), " ".into()),
                (
                    "MCP_EXIT_MARKER".into(),
                    root.path().join("invalid-exit").into_os_string(),
                ),
            ],
        },
    );
    let call_log = root.path().join("calls.jsonl");
    let healthy = stdio_registration(
        project,
        &project_root,
        &call_log,
        &root.path().join("exit"),
        None,
    );
    let provider = mcp_provider(TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![provider_registration],
        Vec::new(),
        vec![registration, invalid_tool, healthy],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    let failures = runtime.project_mcp_failures(project).unwrap();
    assert_eq!(failures.len(), 2);
    assert_eq!(failures[0].server, "broken");
    assert!(failures[0].reason.contains("failed to start"));
    assert_eq!(failures[1].server, "invalid-tool");
    assert!(failures[1].reason.contains("invalid tool schema"));
    assert!(root.path().join("invalid-exit").exists());
    let (task, owner) =
        create_project_and_task_at_root(&runtime, project, project_root.clone()).await;
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    assert!(observe_second_request(&provider).saw_correlated_success);
    assert!(fs::read_to_string(call_log).unwrap().contains(TOOL_TEXT));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(temp.path().join("store.sqlite")).unwrap(),
        temp.path().join("artifacts"),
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
        provider.requests(|requests| !tool_names(&requests[0]).contains(&"echo")),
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
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(runtime_dir.path().join("store.sqlite")).unwrap(),
        runtime_dir.path().join("artifacts"),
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
    for marker in [&start_a, &start_b] {
        let pid: u32 = fs::read_to_string(marker).unwrap().trim().parse().unwrap();
        assert!(pid > 1, "fixture must record a child process ID");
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
}
