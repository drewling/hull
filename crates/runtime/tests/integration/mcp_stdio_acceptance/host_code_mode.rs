use super::*;
use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution, open_project_free_host_runtime};
use std::io::{Read, Write};

fn sse_tool_call(name: &str, arguments: &serde_json::Value) -> String {
    let call = serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":format!("call_{name}"),"type":"function","function":{"name":name,"arguments":arguments.to_string()}}]}}]});
    format!(
        "data: {call}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    )
}

/// Serves one scripted chat-completions reply per request and returns every request body.
fn provider(replies: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for body in replies {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 8192];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&bytes);
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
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
                    if rest.len() >= length {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8_lossy(&bytes).into_owned());
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    (endpoint, server)
}

async fn run_hull_chat(root: &Path) -> Vec<Message> {
    let runtime = open_project_free_host_runtime(root, shell_environment(root).await)
        .await
        .unwrap()
        .runtime;
    let run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "use the echo tool".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("local"),
                    max_output_tokens: Some(64),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let page = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    page.blocks.into_iter().map(|block| block.message).collect()
}

fn write_route(root: &Path, endpoint: &str) {
    fs::write(root.join("provider-routes.json"), serde_json::to_vec(&serde_json::json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "model":"test"}]
    })).unwrap()).unwrap();
}

fn echo_results(messages: &[Message]) -> String {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const CALL_ECHO: &str =
    "return JSON.stringify(await tools.mcp__fixture__echo({text: 'via host'}));";

#[tokio::test]
async fn discovery_preserves_a_rejected_call_until_an_authorized_call_succeeds() {
    let root = tempfile::tempdir().unwrap();
    let calls = root.path().join("calls");
    let (_child, url) = start_http_fixture(
        &calls,
        None,
        &[("MCP_DENY_FIRST_CALL", &root.path().join("denied"))],
    )
    .await;
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({
            "mcpServers": {"fixture": {"type": "http", "url": url}}
        })
        .to_string(),
    )
    .unwrap();
    let list = sse_tool_call("mcp_servers", &serde_json::json!({"action":"list"}));
    let test = sse_tool_call(
        "mcp_servers",
        &serde_json::json!({"action":"test","name":"fixture"}),
    );
    let call = sse_tool_call("code_mode", &serde_json::json!({"code":CALL_ECHO}));
    let (endpoint, server) = provider(vec![
        list.clone(), call.clone(), list.clone(), test, call, list,
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let messages = run_hull_chat(root.path()).await;
    server.join().unwrap();
    let observed: Vec<_> = messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| {
            let ContentBlock::ToolResult(result) = block else {
                return None;
            };
            let hull_core::ToolOutcome::Success { content } = result.outcome() else {
                return None;
            };
            let [ContentBlock::Text { text }] = content.as_slice() else {
                return None;
            };
            let value: serde_json::Value = serde_json::from_str(text).ok()?;
            let row = value.get(0).unwrap_or(&value);
            let outcome = row.get("last_call")?.as_str()?;
            assert_eq!(row["status"], "tools_listed");
            Some(outcome.to_owned())
        })
        .collect();
    assert_eq!(
        observed,
        ["unknown", "needs_sign_in", "needs_sign_in", "succeeded"]
    );
    assert_eq!(call_log_lines(&calls), 1);
}

#[tokio::test]
async fn code_mode_calls_a_host_mcp_server_saved_in_settings() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({"mcpServers": {"fixture": {
            "command": "python3", "args": [fixture(), "stdio"], "cwd": root.path(),
            "env": {"MCP_CALL_LOG": root.path().join("calls")},
        }}})
        .to_string(),
    )
    .unwrap();
    let (endpoint, server) = provider(vec![
        sse_tool_call("code_mode", &serde_json::json!({"code": CALL_ECHO})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let results = echo_results(&run_hull_chat(root.path()).await);
    server.join().unwrap();
    assert!(results.contains("via host"), "{results}");
}

#[tokio::test]
async fn code_mode_calls_a_server_the_agent_just_added_in_the_same_run() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = provider(vec![
        sse_tool_call(
            "mcp_servers",
            &serde_json::json!({"action": "add", "name": "fixture", "transport": "stdio",
                "command": "python3", "args": [fixture(), "stdio"],
                "env": {"MCP_CALL_LOG": root.path().join("calls")}}),
        ),
        sse_tool_call("code_mode", &serde_json::json!({"code": CALL_ECHO})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let results = echo_results(&run_hull_chat(root.path()).await);
    let requests = server.join().unwrap();
    assert!(
        requests[2].contains("mcp__fixture__echo"),
        "the request after the add must offer the new tool"
    );
    assert!(results.contains("via host"), "{results}");
}

const DONE: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

async fn code_mode_results(code: &str) -> String {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = provider(vec![
        sse_tool_call("code_mode", &serde_json::json!({"code": code})),
        DONE.into(),
    ]);
    write_route(root.path(), &endpoint);
    let results = echo_results(&run_hull_chat(root.path()).await);
    server.join().unwrap();
    results
}

#[tokio::test]
async fn code_mode_lookup_uses_the_exposed_names_not_javascript_properties() {
    let results = code_mode_results(
        "return [typeof tools.todo, typeof tools['project.create_routine'], 'nope' in tools, typeof tools.code_mode, typeof tools.toString, Object.keys(tools).includes('todo')].join();",
    )
    .await;
    assert!(
        results.contains("function,undefined,false,undefined,undefined,true"),
        "{results}"
    );
}

#[tokio::test]
async fn code_mode_names_failed_nested_calls_even_when_the_script_returns_ok() {
    let results = code_mode_results(
        "await tools.todo({action: 'bogus'}); await tools.todo({action: 'read'}); return 'ok';",
    )
    .await;
    assert!(results.contains("ok"), "{results}");
    assert!(results.contains("1 of 2 did not succeed"), "{results}");
    assert!(results.contains("todo: error"), "{results}");
}

#[tokio::test]
async fn code_mode_script_that_throws_before_any_call_reports_no_tool_calls() {
    let results = code_mode_results("throw new Error('early');").await;
    assert!(
        results.contains("code_mode_failed") && results.contains("early"),
        "{results}"
    );
    assert!(!results.contains("Tool calls"), "{results}");
}

#[tokio::test]
async fn a_saved_stdio_server_starts_with_the_first_run_not_at_open() {
    let root = tempfile::tempdir().unwrap();
    let started = root.path().join("started");
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({"mcpServers": {"fixture": {
            "command": "python3", "args": [fixture(), "stdio"], "cwd": root.path(),
            "env": {"MCP_START_MARKER": &started},
        }}})
        .to_string(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    assert_eq!(
        call_log_lines(&started),
        0,
        "open must not launch the server"
    );
    let rows = runtime.host_mcp_servers().await.unwrap();
    assert_eq!(
        rows[0].status,
        hull_runtime::HostMcpRecordedStatus::NotObserved
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let (endpoint, server) = provider(vec![
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    run_hull_chat(root.path()).await;
    let requests = server.join().unwrap();
    assert_eq!(call_log_lines(&started), 1, "the first run starts it once");
    assert!(requests[0].contains("mcp__fixture__echo"));
}
