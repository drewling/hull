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
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: runtime.hull_seat_id(),
            message: Message::from_text(Role::User, "use the echo tool"),
            execution: SeatMessageExecution {
                run,
                work: None,
                max_output_tokens: Some(64),
            },
        })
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
    let servers = |arguments: &str| {
        let code = format!("return (await tools.mcp_servers({arguments})).text[0]");
        sse_tool_call("code_mode", &serde_json::json!({ "code": code }))
    };
    let list = servers("{action:'list'}");
    let test = servers("{action:'test', name:'fixture'}");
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
            let value: serde_json::Value = serde_json::from_str(text.lines().next()?).ok()?;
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
            // A whole 1x1 PNG, so Hull keeps it for the model.
            "env": {"MCP_CALL_LOG": root.path().join("calls"), "MCP_IMAGE": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYGAAAAAEAAH2FzhVAAAAAElFTkSuQmCC"},
        }}})
        .to_string(),
    )
    .unwrap();
    let (endpoint, server) = provider(vec![
        sse_tool_call("code_mode", &serde_json::json!({"code": CALL_ECHO})),
        sse_tool_call("code_mode", &serde_json::json!({"code":r#"
            const result = await tools.mcp__fixture__echo({text: 'Window 123 ' + '🌱'.repeat(300000) + 'last-window'});
            if (!result.text[0].includes('last-window')) throw new Error('the script did not get it whole');
            image(result);
            return 'kept the whole result';
        "#})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let results = echo_results(&run_hull_chat(root.path()).await);
    server.join().unwrap();
    assert!(results.contains("via host"), "{results}");
    assert!(results.contains("kept the whole result"), "{results}");
    // The model gets only the images a script asks for, also from a result too large to return.
    let [unasked, asked] = results.lines().collect::<Vec<_>>()[..] else {
        panic!("{results}");
    };
    assert!(
        !unasked.contains("Image {") && unasked.contains("returned image(s) not sent"),
        "{unasked}"
    );
    assert!(asked.contains("Image {"), "{asked}");
}

#[tokio::test]
async fn an_mcp_call_past_its_deadline_ends_the_script_before_it_can_retry() {
    let root = tempfile::tempdir().unwrap();
    // The server holds each call for as long as this gate is open.
    let gate = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let calls = root.path().join("calls");
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({"mcpServers": {"fixture": {
            "command": "python3", "args": [fixture(), "stdio"], "cwd": root.path(),
            "env": {"MCP_CALL_LOG": calls, "MCP_CALL_GATE": gate.local_addr().unwrap().to_string()},
        }}})
        .to_string(),
    )
    .unwrap();
    let retry = "for (let i = 0; i < 3; i++) { try { await tools.mcp__fixture__echo({text: 'x'}); } catch {} } return 'retried';";
    let (endpoint, server) = provider(vec![
        sse_tool_call("code_mode", &serde_json::json!({"code": retry})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let skip_deadline = async {
        crate::eventually(Duration::from_secs(30), "the server gets the call", || {
            calls.exists() && call_log_lines(&calls) == 1
        })
        .await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(301)).await;
        tokio::time::resume();
        // Lets the server exit. Hull's elapsed deadline still decides the call.
        drop(gate);
    };
    let (messages, ()) = tokio::time::timeout(Duration::from_secs(600), async {
        tokio::join!(run_hull_chat(root.path()), skip_deadline)
    })
    .await
    .unwrap();
    server.join().unwrap();
    let results = echo_results(&messages);
    assert!(
        results.contains("mcp__fixture__echo: unknown") && !results.contains("retried"),
        "{results}"
    );
    assert_eq!(call_log_lines(&calls), 1);
}

#[tokio::test]
async fn code_mode_calls_a_server_the_agent_just_added_in_the_same_run() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = provider(vec![
        sse_tool_call(
            "code_mode",
            &serde_json::json!({"code": format!(
                "return await tools.mcp_servers({})",
                serde_json::json!({"action": "add", "name": "fixture", "transport": "stdio",
                    "command": "python3", "args": [fixture(), "stdio"],
                    "env": {"MCP_CALL_LOG": root.path().join("calls")}})
            )}),
        ),
        sse_tool_call("code_mode", &serde_json::json!({"code": CALL_ECHO})),
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    ]);
    write_route(root.path(), &endpoint);
    let results = echo_results(&run_hull_chat(root.path()).await);
    let requests = server.join().unwrap();
    assert!(
        requests[1].contains("mcp__fixture: MCP server"),
        "the request after the add must offer the new server"
    );
    assert!(results.contains("via host"), "{results}");
}
