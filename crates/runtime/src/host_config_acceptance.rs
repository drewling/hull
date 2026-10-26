use super::{host_tool_registrations, load_project_mcp_servers};
use crate::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode};
use futures_util::stream;
use hull_core::ToolOutcome;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_store::Store;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const MCP_TOOL_TEXT: &str = "fixture round trip";
const MCP_PROVIDER_CALL: &str = "configured-project-mcp-call";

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
                    "MCP_EXIT_MARKER": exit_marker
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
        "echo",
    ] {
        assert!(
            offered_tools.iter().any(|name| name == required),
            "missing {required}"
        );
    }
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
async fn configured_project_mcp_runs_through_shared_host_tool_registry() {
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
