use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage, ToolOutcome,
};
use hull_mcp::StdioServer;
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    McpServerRegistration, ProviderRegistration, Runtime, RuntimeCommand, RuntimeError,
    ShutdownMode,
};
use hull_store::Store;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

const PROVIDER_CALL_ID: &str = "qa-mcp-call-1";
const ROUTE: &str = "qa-mcp-route";
const TOOL_TEXT: &str = "fixture round trip";

#[derive(Default)]
struct NextRequestObservation {
    saw_tool_schema: bool,
    schema_pattern: Option<String>,
    saw_correlated_success: bool,
    saw_denied_result: bool,
}

struct McpProvider {
    requests: AtomicUsize,
    observation: Arc<Mutex<Option<NextRequestObservation>>>,
    observed_schemas: Arc<Mutex<Vec<Vec<String>>>>,
    call_text: String,
    propose_call: bool,
}

impl Provider for McpProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let index = self.requests.fetch_add(1, Ordering::SeqCst);
        let schemas = request
            .tools()
            .iter()
            .map(|schema| schema.name.clone())
            .collect::<Vec<_>>();
        let schema_pattern = request
            .tools()
            .iter()
            .find(|schema| schema.name == "echo")
            .and_then(|schema| schema.schema["properties"]["text"]["pattern"].as_str())
            .map(str::to_owned);
        let observation = self.observation.clone();
        self.observed_schemas.lock().unwrap().push(schemas.clone());
        let text = self.call_text.clone();
        let propose_call = self.propose_call;
        Box::pin(async move {
            if index & 1 == 0 {
                if !propose_call {
                    return Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta(
                            "no project-scoped tools available".into(),
                        )),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream);
                }
                let provider_call_id = ProviderCallId::new(PROVIDER_CALL_ID).unwrap();
                let arguments = serde_json::json!({"text": text});
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "echo".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 7,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                let mut calls = Vec::new();
                let mut results = Vec::new();
                for message in request.messages() {
                    for block in message.content() {
                        match block {
                            ContentBlock::ToolCall(call) => calls.push(call),
                            ContentBlock::ToolResult(result) => results.push(result),
                            _ => {}
                        }
                    }
                }
                let correlated = calls.iter().any(|call| {
                    call.provider_call_id()
                        .is_some_and(|id| id.as_str() == PROVIDER_CALL_ID)
                        && results.iter().any(|result| {
                            result.call_id() == call.id()
                                && matches!(result.outcome(), ToolOutcome::Success { content }
                                if content.iter().any(|block| matches!(block,
                                    ContentBlock::Text { text } if text == TOOL_TEXT
                                )))
                        })
                });
                let denied = results
                    .iter()
                    .any(|result| matches!(result.outcome(), ToolOutcome::Denied { .. }));
                *observation.lock().unwrap() = Some(NextRequestObservation {
                    saw_tool_schema: schemas.iter().any(|name| name == "echo"),
                    schema_pattern,
                    saw_correlated_success: correlated,
                    saw_denied_result: denied,
                });
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("tool result observed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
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

fn route_and_provider(provider: Arc<McpProvider>) -> (Route, ProviderRegistration, RouteId) {
    let route_id = RouteId::from(ROUTE);
    let provider_id = ProviderId::from("qa-mcp-scripted-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "qa-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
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

async fn create_project_and_task(runtime: &Runtime, project: ProjectId) -> (TaskId, SeatId) {
    let task = TaskId::new();
    let owner = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "F5a3 public acceptance".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "MCP owner".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "exercise MCP through Runtime".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    (task, owner)
}

async fn create_task_for_project(runtime: &Runtime, project: ProjectId) -> (TaskId, SeatId) {
    let task = TaskId::new();
    let owner = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "MCP owner".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "exercise MCP session reuse".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    (task, owner)
}

fn generate_command(project: ProjectId, task: TaskId, owner: SeatId) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"f5a3 route revision"),
        ),
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "call the discovered echo tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    }
}

fn stdio_registration(
    project: ProjectId,
    root: &Path,
    call_log: &Path,
    exit_marker: &Path,
) -> McpServerRegistration {
    let start_marker = call_log.with_extension("started");
    let server = StdioServer {
        program: "python3".into(),
        arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
        working_directory: root.to_path_buf(),
        environment: vec![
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
        ],
    };
    McpServerRegistration::stdio(
        project,
        root,
        server,
        auth_hash(b"qa credential ref"),
        auth_hash(b"qa credential revision"),
        auth_hash(b"qa auth context"),
    )
    .unwrap()
}

async fn start_http_fixture(root: &Path, call_log: &Path) -> (tokio::process::Child, String) {
    let mut child = Command::new("python3")
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", call_log)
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
    let _ = root;
    (child, endpoint)
}

async fn exercise_successful_transport(
    project: ProjectId,
    registration: McpServerRegistration,
    call_log: &Path,
) {
    let temp = tempfile::tempdir().unwrap();
    let observation = Arc::new(Mutex::new(None));
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: observation.clone(),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: TOOL_TEXT.into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let store = Store::open(temp.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_mcp_servers(
        store,
        temp.path().join("artifacts"),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let initial_counts = runtime
        .mcp_session_counts()
        .await
        .expect("Runtime should report its open MCP transport");
    assert_eq!(initial_counts.len(), 1);
    assert_eq!(initial_counts[0].open_transports, 1);
    let session_id = initial_counts[0].id;
    let encoded = serde_json::to_value(&initial_counts).expect("count snapshot should serialize");
    let row = encoded[0]
        .as_object()
        .expect("count row should be a JSON object");
    assert_eq!(
        row.len(),
        2,
        "the serialized row should contain only redacted fields"
    );
    assert!(row.contains_key("id"));
    assert!(row.contains_key("open_transports"));
    let repeated_counts = runtime
        .mcp_session_counts()
        .await
        .expect("Runtime should repeat its session snapshot");
    assert_eq!(repeated_counts[0].id, session_id);
    let (task, owner) = create_project_and_task(&runtime, project).await;
    runtime
        .submit(generate_command(project, task, owner))
        .await
        .unwrap();
    assert_eq!(
        provider.requests.load(Ordering::SeqCst),
        2,
        "tool result must be sent in a second provider request"
    );
    let observed = observation
        .lock()
        .unwrap()
        .take()
        .expect("second provider request observation");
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
    let closed_counts = runtime
        .mcp_session_counts()
        .await
        .expect("Runtime should report completed MCP cleanup");
    assert_eq!(closed_counts.len(), 1);
    assert_eq!(closed_counts[0].id, session_id);
    assert_eq!(closed_counts[0].open_transports, 0);
    drop(runtime);
}

#[tokio::test]
async fn public_runtime_round_trips_tools_over_real_stdio_and_streamable_http() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let stdio_log = root.path().join("stdio-calls.jsonl");
    let exit_marker = root.path().join("stdio-exited");
    let stdio_project = ProjectId::new();
    exercise_successful_transport(
        stdio_project,
        stdio_registration(stdio_project, &project_root, &stdio_log, &exit_marker),
        &stdio_log,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(60), async {
        while !exit_marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Runtime shutdown must close its owned stdio session");

    let http_log = root.path().join("http-calls.jsonl");
    let (mut http_child, endpoint) = start_http_fixture(root.path(), &http_log).await;
    let http_project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        http_project,
        &project_root,
        endpoint,
        None,
        auth_hash(b"qa credential ref http"),
        auth_hash(b"qa credential revision http"),
        auth_hash(b"qa auth context http"),
    )
    .unwrap();
    exercise_successful_transport(http_project, registration, &http_log).await;
    http_child.kill().await.unwrap();
    let _ = http_child.wait().await;
}

#[tokio::test]
async fn runtime_counts_project_host_mcp_transport_until_cleanup_completes() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let data_dir = root.path().join("data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    let call_log = root.path().join("project-host-calls.jsonl");
    let exit_marker = root.path().join("project-host-exited");
    let config = serde_json::json!({
        "mcpServers": {
            "fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [fixture().to_string_lossy(), "stdio"],
                "env": {
                    "MCP_CALL_LOG": call_log.to_string_lossy(),
                    "MCP_EXIT_MARKER": exit_marker.to_string_lossy(),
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
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project MCP count proof".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();

    let open_counts = runtime
        .mcp_session_counts()
        .await
        .expect("project host MCP session should appear in Runtime snapshot");
    assert_eq!(open_counts.len(), 1);
    assert_eq!(open_counts[0].open_transports, 1);
    let session_id = open_counts[0].id;
    let serialized = serde_json::to_string(&open_counts).unwrap();
    assert!(
        !serialized.contains(&project_root.to_string_lossy().to_string()),
        "serialized count must not disclose the project root"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let closed_counts = runtime
        .mcp_session_counts()
        .await
        .expect("Runtime should report project-host cleanup completion");
    assert_eq!(closed_counts.len(), 1);
    assert_eq!(closed_counts[0].id, session_id);
    assert_eq!(closed_counts[0].open_transports, 0);
    tokio::time::timeout(Duration::from_secs(60), async {
        while !exit_marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("project MCP server should exit after Runtime shutdown");
}

#[tokio::test]
async fn public_runtime_returns_explicit_setup_error_when_stdio_server_cannot_start() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let registration = McpServerRegistration::stdio(
        project,
        &project_root,
        StdioServer {
            program: root.path().join("missing-mcp-server"),
            arguments: Vec::new(),
            working_directory: project_root.clone(),
            environment: Vec::new(),
        },
        auth_hash(b"qa missing-server credential ref"),
        auth_hash(b"qa missing-server credential revision"),
        auth_hash(b"qa missing-server auth context"),
    )
    .unwrap();

    let result = Runtime::new_with_mcp_servers(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        vec![registration],
    )
    .await;

    assert!(matches!(result, Err(RuntimeError::McpSetup)));
}

#[tokio::test]
async fn runtime_excludes_foreign_schema_and_denies_forced_call_without_server_invocation() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("calls.jsonl");
    let registered_project = ProjectId::new();
    let run_project = ProjectId::new();
    let registration = stdio_registration(
        registered_project,
        &project_root,
        &call_log,
        &root.path().join("exit"),
    );
    let temp = tempfile::tempdir().unwrap();
    let observation = Arc::new(Mutex::new(None));
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: observation.clone(),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "denied".into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(temp.path().join("store.sqlite")).unwrap(),
        temp.path().join("artifacts"),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task(&runtime, run_project).await;
    let result = runtime
        .submit(generate_command(run_project, task, owner))
        .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        while !root.path().join("exit").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Runtime shutdown should close the denied-path stdio session");
    assert!(
        result.is_ok(),
        "scope mismatch should be durably returned as a denied ToolResult, got {:?}",
        result.as_ref().err()
    );
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    assert!(
        observation
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|seen| seen.saw_denied_result)
    );
    assert!(
        provider.observed_schemas.lock().unwrap()[0]
            .iter()
            .all(|name| name != "echo"),
        "foreign-project tool schema must not be sent to the provider"
    );
    assert_eq!(
        call_log_lines(&call_log),
        0,
        "unauthorized project scope must not reach tools/call"
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "The project-isolation acceptance journey verifies cross-call routing, per-registration process counts, and teardown together."
)]
// Runtime keeps one session per registration; this proves repeated calls reuse
// those owned sessions without asserting MCP-pool behavior or key coalescing.
async fn identical_tool_names_are_isolated_and_dispatched_by_project() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let log_a = root.path().join("project-a-calls.jsonl");
    let log_b = root.path().join("project-b-calls.jsonl");
    let exit_a = root.path().join("project-a-exit");
    let exit_b = root.path().join("project-b-exit");
    let start_a = log_a.with_extension("started");
    let start_b = log_b.with_extension("started");
    let server_a = stdio_registration(project_a, &project_root, &log_a, &exit_a);
    let server_b = stdio_registration(project_b, &project_root, &log_b, &exit_b);
    let runtime_dir = tempfile::tempdir().unwrap();
    let observation = Arc::new(Mutex::new(None));
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation,
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: TOOL_TEXT.into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider);
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(runtime_dir.path().join("store.sqlite")).unwrap(),
        runtime_dir.path().join("artifacts"),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![server_a, server_b],
    )
    .await
    .expect("same tool name should be valid in different project scopes");
    let (task_a, owner_a) = create_project_and_task(&runtime, project_a).await;
    let (task_b, owner_b) = create_project_and_task(&runtime, project_b).await;

    runtime
        .submit(generate_command(project_a, task_a, owner_a))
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

    runtime
        .submit(generate_command(project_b, task_b, owner_b))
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
    runtime
        .submit(generate_command(project_a, task_a_again, owner_a_again))
        .await
        .unwrap();
    assert_eq!(call_log_lines(&log_a), 2, "project A reuses its session");
    assert_eq!(
        call_log_lines(&log_b),
        1,
        "repeated project A work must not reach B's server"
    );
    let (retry_task_for_b, retry_owner_for_b) = create_task_for_project(&runtime, project_b).await;
    runtime
        .submit(generate_command(
            project_b,
            retry_task_for_b,
            retry_owner_for_b,
        ))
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
    for marker in [&exit_a, &exit_b] {
        tokio::time::timeout(Duration::from_secs(60), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Runtime drop should close each owned stdio session");
    }
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public disconnect/reopen acceptance journey keeps dispatch, durable Unknown, and no-replay assertions together."
)]
async fn runtime_disconnect_after_server_receipt_is_unknown_and_not_replayed_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        &project_root,
        endpoint,
        None,
        auth_hash(b"qa credential ref disconnect"),
        auth_hash(b"qa credential rev disconnect"),
        auth_hash(b"qa auth disconnect"),
    )
    .unwrap();
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let observation = Arc::new(Mutex::new(None));
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation,
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "stall".into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        store,
        &artifacts,
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task(&runtime, project).await;
    let command_id = CommandId::new();
    let run_id = RunId::new();
    let attempt_id = AttemptId::new();
    let message_id = MessageId::new();
    let command = move || RuntimeCommand::Generate {
        command_id,
        run: run_id,
        attempt: attempt_id,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"f5a3 route revision"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "call the discovered echo tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    let call = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.submit(command()).await }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while call_log_lines(&call_log) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must record tools/call before disconnect");
    child.kill().await.unwrap();
    let _ = child.wait().await;
    let result = tokio::time::timeout(Duration::from_secs(60), call)
        .await
        .unwrap()
        .unwrap();
    assert!(
        result.is_err(),
        "lost response must not be reported as successful generation"
    );
    let events = store_observer
        .events_after(project, hull_core::EventCursor::ZERO, 10_000)
        .unwrap()
        .events;
    assert!(
        events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )),
        "disconnect after server receipt must persist Unknown settlement"
    );
    assert_eq!(call_log_lines(&call_log), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);

    let reopened_store = Store::open(&store_path).unwrap();
    let reopened_store_observer = reopened_store.clone();
    let fresh_provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: Arc::new(Mutex::new(None)),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "no call".into(),
        propose_call: false,
    });
    let (fresh_route, fresh_registration, _) = route_and_provider(fresh_provider.clone());
    let reopened = Runtime::new(
        reopened_store,
        artifacts,
        vec![fresh_route],
        vec![fresh_registration],
    )
    .unwrap();
    let recovery = reopened_store_observer
        .startup_recovery_snapshot(project, 100)
        .unwrap();
    assert!(
        !reopened_store_observer
            .project_has_recovery_blockers(project)
            .unwrap(),
        "terminal unknown outcome should not block the reopened project: {recovery:?}"
    );
    let replay = reopened.submit(command()).await;
    assert!(
        matches!(replay, Err(RuntimeError::PreviousRunUncertain)),
        "uncertain run should replay as PreviousRunUncertain, never a fresh provider/tool call"
    );
    assert_eq!(
        provider.requests.load(Ordering::SeqCst),
        1,
        "replay must not call provider again"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "replay must not invoke server again"
    );
    let (fresh_task, fresh_owner) = create_task_for_project(&reopened, project).await;
    reopened
        .submit(generate_command(project, fresh_task, fresh_owner))
        .await
        .expect("new work should start while the prior MCP outcome remains unknown");
    assert_eq!(
        fresh_provider.requests.load(Ordering::SeqCst),
        1,
        "fresh work should reach its provider"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "fresh work must not replay the original MCP effect"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public cancellation/reopen acceptance journey keeps server receipt, cancellation, durable Unknown, and no-replay assertions together."
)]
async fn runtime_cancel_after_mcp_receipt_persists_unknown_and_prevents_replay() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        &project_root,
        endpoint,
        None,
        auth_hash(b"qa credential ref cancel"),
        auth_hash(b"qa credential rev cancel"),
        auth_hash(b"qa auth cancel"),
    )
    .unwrap();
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: Arc::new(Mutex::new(None)),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "stall".into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        store,
        &artifacts,
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task(&runtime, project).await;
    let command_id = CommandId::new();
    let run_id = RunId::new();
    let attempt_id = AttemptId::new();
    let message_id = MessageId::new();
    let make_generate = move || RuntimeCommand::Generate {
        command_id,
        run: run_id,
        attempt: attempt_id,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"f5a3 route revision"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "call the discovered echo tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    let generation = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.submit(make_generate()).await }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while call_log_lines(&call_log) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must record tools/call before cancellation");

    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run: run_id,
        })
        .await
        .expect("cancellation should persist before signalling the active call");
    let generation_result = tokio::time::timeout(Duration::from_secs(60), generation)
        .await
        .expect("cancelled Generate should finish promptly")
        .unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "public Generate should report cancellation, got {generation_result:?}"
    );

    let events = store_observer
        .events_after(project, hull_core::EventCursor::ZERO, 10_000)
        .unwrap()
        .events;
    assert!(
        events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )),
        "post-dispatch cancellation must persist Unknown settlement"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "fixture received one tools/call"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);
    let reopened =
        Runtime::new(Store::open(&store_path).unwrap(), artifacts, vec![], vec![]).unwrap();
    let replay = reopened.submit(make_generate()).await;
    assert!(
        matches!(
            replay,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "replay of the cancelled command must remain cancelled, got {replay:?}"
    );
    assert_eq!(
        provider.requests.load(Ordering::SeqCst),
        1,
        "cancelled replay must not call provider again"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "cancelled replay must not invoke MCP server again"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    child.kill().await.unwrap();
    let _ = child.wait().await;
}
