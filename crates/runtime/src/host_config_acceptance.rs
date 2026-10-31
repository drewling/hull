use super::{host_tool_registrations, load_project_mcp_servers};
use crate::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolExecutionContext, ToolFuture,
    ToolRegistration,
};
use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, ToolSchema,
};
use hull_core::{ToolCall, ToolOutcome};
use hull_providers::adapters::{AuthError, CredentialSource, Secret};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
use hull_store::Store;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const MCP_TOOL_TEXT: &str = "fixture round trip";
const MCP_PROVIDER_CALL: &str = "configured-project-mcp-call";
const OPENROUTER_FIXTURE_KEY: &str = "openrouter-local-fixture-key";

struct FixtureOpenrouterCredentials;

impl CredentialSource for FixtureOpenrouterCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new(OPENROUTER_FIXTURE_KEY))
    }
}

struct AddFixtureTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

impl crate::RuntimeTool for AddFixtureTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let result = call.arguments()["a"].as_i64().unwrap_or_default()
            + call.arguments()["b"].as_i64().unwrap_or_default();
        Box::pin(async move {
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: result.to_string(),
                }],
            })
        })
    }
}

fn read_fixture_request(stream: &mut TcpStream) -> (String, bool, serde_json::Value) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut content_length = 0;
    let mut authorization_matches_fixture = false;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>().unwrap();
            } else if name.eq_ignore_ascii_case("authorization") {
                authorization_matches_fixture =
                    value.trim() == format!("Bearer {OPENROUTER_FIXTURE_KEY}");
            }
        }
    }
    let mut body = vec![0; content_length];
    reader.read_exact(&mut body).unwrap();
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    (
        request_line.trim().to_owned(),
        authorization_matches_fixture,
        request,
    )
}

fn write_sse_fixture(stream: &mut TcpStream, events: &[serde_json::Value]) {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .unwrap();
}

fn openrouter_tool_call_events() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {"type": "function_call", "call_id": "call_fixture", "name": "add"}
        }),
        serde_json::json!({
            "type": "response.function_call_arguments.done",
            "output_index": 0,
            "arguments": "{\"a\":2,\"b\":3}"
        }),
        serde_json::json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "function_call",
                "call_id": "call_fixture",
                "name": "add",
                "arguments": "{\"a\":2,\"b\":3}"
            }
        }),
        serde_json::json!({"type": "response.completed", "response": {"usage": {"input_tokens": 1, "output_tokens": 1}}}),
    ]
}

fn openrouter_final_events() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({"type": "response.output_text.delta", "delta": "5"}),
        serde_json::json!({"type": "response.completed", "response": {"usage": {"input_tokens": 1, "output_tokens": 1}}}),
    ]
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This acceptance test keeps route loading, adapter dispatch, durable tool execution, and the follow-up request in one end-to-end proof."
)]
async fn configured_openrouter_responses_route_executes_an_inert_tool_locally() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let config = serde_json::json!({
        "default_route": "fixture-route",
        "routes": [{
            "id": "fixture-route",
            "provider_id": "openrouter-fixture",
            "provider": "openrouter",
            "endpoint": endpoint,
            "model": "nvidia/nemotron-3-ultra-550b-a55b:free",
            "auth": "api_key",
            "max_output_tokens": 64
        }]
    });
    fs::write(
        crate::host_config::host_provider_routes_path(&data_dir),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for events in [openrouter_tool_call_events(), openrouter_final_events()] {
            let (mut stream, _) = listener.accept().unwrap();
            let (request_line, authorization_matches_fixture, request) =
                read_fixture_request(&mut stream);
            write_sse_fixture(&mut stream, &events);
            requests.push((request_line, authorization_matches_fixture, request));
        }
        requests
    });

    let credentials: Arc<dyn CredentialSource> = Arc::new(FixtureOpenrouterCredentials);
    let routes = crate::host_config::load_host_provider_routes_with_sources(
        &data_dir,
        |_| unreachable!("OpenRouter API-key configuration must not initialize SIWC"),
        &credentials,
    )
    .unwrap();
    let route_id = routes.default_route.clone().unwrap();
    let provider_id = routes.providers[0].id.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let tool_schema = serde_json::json!({
        "type": "object",
        "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}},
        "required": ["a", "b"],
        "additionalProperties": false
    });
    let runtime = Runtime::new_with_tools(
        Store::open(temp.path().join("store.sqlite")).unwrap(),
        temp.path().join("artifacts"),
        routes.routes,
        routes.providers,
        vec![ToolRegistration::new(Arc::new(AddFixtureTool {
            schema: ToolSchema {
                name: "add".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&tool_schema).unwrap()),
                schema: tool_schema,
            },
            calls: calls.clone(),
        }))],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "OpenRouter fixture".into(),
            root: Some(temp.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Fixture runner".into(),
            role: "builder".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Use the inert add tool".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: route_id,
            route_source: SourceRevision::new(
                ProjectRelativePath::new("provider-routes.json").unwrap(),
                ContentHash::sha256(b"local OpenRouter Responses fixture"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Add 2 and 3 using the add tool".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let requests = server.join().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(requests.len(), 2);
    for (path, authorization_matches_fixture, _) in &requests {
        assert_eq!(path, "POST /v1/responses HTTP/1.1");
        assert!(*authorization_matches_fixture);
    }
    let first_request = &requests[0].2;
    assert_eq!(
        first_request["model"],
        "nvidia/nemotron-3-ultra-550b-a55b:free"
    );
    assert_eq!(first_request["tools"][0]["name"], "add");
    let second_input = requests[1].2["input"].as_array().unwrap();
    assert!(
        second_input
            .iter()
            .any(|item| { item["type"] == "function_call_output" && item["output"] == "5" })
    );
    assert_eq!(provider_id.as_str(), "openrouter-fixture");
}

struct ConfiguredMcpProvider {
    calls: AtomicUsize,
    offered_tools: Arc<Mutex<Vec<String>>>,
    observed_success: Arc<Mutex<bool>>,
}

impl Provider for ConfiguredMcpProvider {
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
        let call_index = self.calls.fetch_add(1, Ordering::SeqCst);
        if call_index == 0 {
            *self.offered_tools.lock().unwrap() = request
                .tools()
                .iter()
                .map(|tool| tool.name.clone())
                .collect();
            let provider_call_id = ProviderCallId::new(MCP_PROVIDER_CALL).unwrap();
            let arguments = serde_json::json!({"text": "fixture round trip"});
            return Box::pin(async move {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "web_search".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "web_search".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        let observed_success = self.observed_success.clone();
        let success = request
            .messages()
            .iter()
            .flat_map(Message::content)
            .any(|block| {
                matches!(block,
                    ContentBlock::ToolResult(result)
                        if matches!(result.outcome(), ToolOutcome::Success { content }
                            if content.iter().any(|block| matches!(block,
                                ContentBlock::Text { text } if text == MCP_TOOL_TEXT
                            )))
                )
            });
        Box::pin(async move {
            *observed_success.lock().unwrap() = success;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(
                    "configured MCP result observed".into(),
                )),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn route_and_provider(
    provider: Arc<ConfiguredMcpProvider>,
) -> (Route, ProviderRegistration, RouteId) {
    let route_id = RouteId::from("configured-mcp-test-route");
    let provider_id = ProviderId::from("configured-mcp-test-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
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
            name: "configured MCP fixture provider".into(),
            adapter: provider,
        },
        route_id,
    )
}

fn project_mcp_fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py")
}

fn write_project_mcp_config(project_root: &Path, call_log: &Path, exit_marker: &Path) {
    let config = serde_json::json!({
        "mcpServers": {
            "acceptance-fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [project_mcp_fixture_path(), "stdio"],
                "env": {
                    "MCP_CALL_LOG": call_log,
                    "MCP_EXIT_MARKER": exit_marker,
                    "MCP_TOOL_NAME": "web_search"
                }
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}

fn assert_shared_tools_and_mcp_result(
    offered_tools: &Mutex<Vec<String>>,
    observed_success: &Mutex<bool>,
    call_log: &Path,
) {
    let offered_tools = offered_tools.lock().unwrap();
    for required in [
        "shell",
        "project.read_file",
        "project.write_file",
        "project.edit",
        "project.grep",
        "project.glob",
        "project.list_dir",
        "project.apply_patch",
        "todo",
        "web_search",
    ] {
        assert!(
            offered_tools.iter().any(|name| name == required),
            "missing {required}"
        );
    }
    assert!(!offered_tools.iter().any(|name| name == "web_fetch"));
    assert!(
        *observed_success.lock().unwrap(),
        "provider must receive the MCP tool result"
    );
    assert_eq!(
        fs::read_to_string(call_log).unwrap().lines().count(),
        1,
        "the project-configured server should receive exactly one call"
    );
}

#[tokio::test]
async fn configured_project_mcp_can_use_retired_builtin_name() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("project");
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let call_log = temp.path().join("mcp-calls.jsonl");
    let exit_marker = temp.path().join("mcp-exited");
    write_project_mcp_config(&project_root, &call_log, &exit_marker);

    let provider = Arc::new(ConfiguredMcpProvider {
        calls: AtomicUsize::new(0),
        offered_tools: Arc::new(Mutex::new(Vec::new())),
        observed_success: Arc::new(Mutex::new(false)),
    });
    let offered_tools = provider.offered_tools.clone();
    let observed_success = provider.observed_success.clone();
    let (route, provider_registration, route_id) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(temp.path().join("store.sqlite")).unwrap(),
        temp.path().join("artifacts"),
        vec![route],
        vec![provider_registration],
        host_tool_registrations(project, &project_root, &data_dir),
        load_project_mcp_servers(project, &project_root).unwrap(),
    )
    .await
    .unwrap();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Configured MCP acceptance".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Acceptance builder".into(),
            role: "builder".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Call the configured MCP fixture".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: route_id,
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"configured MCP acceptance route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Call the configured echo tool".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    assert_shared_tools_and_mcp_result(&offered_tools, &observed_success, &call_log);
}

#[tokio::test]
async fn invalid_project_mcp_startup_is_an_explicit_runtime_failure() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let config = serde_json::json!({
        "mcpServers": {
            "unavailable": {
                "type": "stdio",
                "command": temp.path().join("missing-mcp-server"),
                "args": []
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let registrations = load_project_mcp_servers(project, &project_root).unwrap();
    let result = Runtime::new_with_mcp_servers(
        Store::open(temp.path().join("store.sqlite")).unwrap(),
        temp.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        host_tool_registrations(project, &project_root, temp.path()),
        registrations,
    )
    .await;
    assert!(matches!(result, Err(crate::RuntimeError::McpSetup)));
}
