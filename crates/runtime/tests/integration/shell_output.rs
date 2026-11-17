use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    time::Duration,
};

use hull_core::{CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use serde_json::{Value, json};

fn tool_result(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(|value| value.get("task_id").is_some()),
        Value::Array(items) => items.iter().rev().find_map(tool_result),
        Value::Object(items) => items.values().find_map(tool_result),
        _ => None,
    }
}

fn request(socket: &mut std::net::TcpStream) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = socket.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "provider request ended early");
        bytes.extend_from_slice(&buffer[..count]);
        let Some(split) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&bytes[..split]);
        let length = head
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            })
            .unwrap();
        if bytes.len() >= split + 4 + length {
            return serde_json::from_slice(&bytes[split + 4..split + 4 + length]).unwrap();
        }
    }
}

fn response(socket: &mut std::net::TcpStream, body: &str) {
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn tool_call(index: usize, arguments: &Value) -> String {
    let event = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":format!("call-{index}"),"type":"function","function":{"name":"shell","arguments":arguments.to_string()}}]}}]});
    format!(
        "data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    )
}

fn shell_provider(listener: TcpListener, project: ProjectId) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut task_id = String::new();
        let mut output = String::new();
        let mut completed = false;
        for index in 0..100 {
            let (mut socket, _) = listener.accept().unwrap();
            let request = request(&mut socket);
            let arguments = if index == 0 {
                json!({"project_id":project,"action":"start","command":"printf 'START🦀'; head -c 100000 /dev/zero | tr '\\0' x; printf END"})
            } else {
                let result = tool_result(&request).expect("shell result in provider context");
                if task_id.is_empty() {
                    task_id = result["task_id"].as_str().unwrap().to_owned();
                }
                let after_offset = if completed {
                    assert_eq!(result["gap"], false, "output must remain available");
                    output.push_str(result["output"].as_str().unwrap());
                    if output.contains("END") {
                        response(
                            &mut socket,
                            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                        );
                        break;
                    }
                    result["next_offset"].as_u64().unwrap()
                } else {
                    completed = result["status"] == "completed";
                    0
                };
                json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":after_offset,"max_bytes":65536})
            };
            response(&mut socket, &tool_call(index, &arguments));
        }
        output
    })
}

async fn send_shell_turn(runtime: &hull_runtime::Runtime) -> RunId {
    let run = RunId::new();
    let result = runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Run shell".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run,
                work: None,
                route: RouteId::from("local"),
                max_output_tokens: Some(512),
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    assert!(result.is_ok(), "{result:?}");
    run
}

#[tokio::test]
async fn background_shell_output_can_be_read_from_the_start_after_large_output() {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::write(root.path().join("provider-routes.json"), serde_json::to_vec(&json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "model":"test"}]
    })).unwrap()).unwrap();
    let server = shell_provider(listener, project);
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    runtime
        .create_project(CommandId::new(), project, "Project".into(), project_root)
        .await
        .unwrap();
    let _run = send_shell_turn(&runtime).await;
    let output = server.join().unwrap();
    assert!(output.contains("START🦀"));
    assert!(output.contains("END"));
    assert_eq!(output.bytes().filter(|byte| *byte == b'x').count(), 100000);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn foreground_provider(
    listener: TcpListener,
    project: ProjectId,
) -> std::thread::JoinHandle<Option<String>> {
    std::thread::spawn(move || {
        let mut result = None;
        let mut task_id = String::new();
        let mut output = String::new();
        for index in 0..8 {
            let (mut socket, _) = listener.accept().unwrap();
            let input = request(&mut socket);
            if index == 0 {
                response(
                    &mut socket,
                    &tool_call(
                        index,
                        &json!({"project_id":project,"action":"run","command":"printf x >> execution-count; printf 'START🦀'; head -c 100000 /dev/zero | tr '\\0' x; printf END"}),
                    ),
                );
                continue;
            }
            let page = tool_result(&input);
            if page.is_none() {
                response(
                    &mut socket,
                    "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                );
                break;
            }
            let page = page.unwrap();
            if task_id.is_empty() {
                task_id = page["task_id"].as_str().unwrap().to_owned();
            }
            assert_eq!(page["gap"], false);
            output.push_str(page["output"].as_str().unwrap());
            if output.contains("END") {
                result = Some(output);
                response(
                    &mut socket,
                    "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                );
                break;
            }
            assert_eq!(page["has_more"], true, "continuation must be disclosed");
            let offset = page["next_offset"].as_u64().unwrap();
            response(
                &mut socket,
                &tool_call(
                    index,
                    &json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":offset,"max_bytes":65536}),
                ),
            );
        }
        result
    })
}

#[tokio::test]
async fn foreground_shell_large_output_can_be_continued_without_rerunning() {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::write(root.path().join("provider-routes.json"), serde_json::to_vec(&json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "model":"test"}]
    })).unwrap()).unwrap();
    let server = foreground_provider(listener, project);
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Project".into(),
            project_root.clone(),
        )
        .await
        .unwrap();
    let _run = send_shell_turn(&runtime).await;
    let output = server
        .join()
        .unwrap()
        .expect("foreground output returned no continuation");
    assert_eq!(
        std::fs::read_to_string(project_root.join("execution-count")).unwrap(),
        "x"
    );
    assert!(output.contains("START🦀"));
    assert!(output.contains("END"));
    assert_eq!(output.bytes().filter(|byte| *byte == b'x').count(), 100000);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn foreground_wire_provider(
    listener: TcpListener,
    project: ProjectId,
    command: &'static str,
    timeout: Option<u64>,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        request(&mut socket);
        response(
            &mut socket,
            &tool_call(
                0,
                &if let Some(timeout) = timeout {
                    json!({"project_id":project,"action":"run","command":command,"timeout_seconds":timeout})
                } else {
                    json!({"project_id":project,"action":"run","command":command})
                },
            ),
        );
        let (mut socket, _) = listener.accept().unwrap();
        let input = request(&mut socket);
        let text = input["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .to_owned();
        response(
            &mut socket,
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        );
        text
    })
}

async fn foreground_wire_result(
    command: &'static str,
    timeout: Option<u64>,
) -> (String, hull_core::ToolOutcome) {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::write(root.path().join("provider-routes.json"), serde_json::to_vec(&json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "model":"test"}]
    })).unwrap()).unwrap();
    let server = foreground_wire_provider(listener, project, command, timeout);
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    runtime
        .create_project(CommandId::new(), project, "Project".into(), project_root)
        .await
        .unwrap();
    let run = send_shell_turn(&runtime).await;
    let page = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    let outcome = page
        .blocks
        .iter()
        .flat_map(|row| row.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        })
        .unwrap();
    let wire = server.join().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (wire, outcome)
}

#[tokio::test]
async fn foreground_shell_preserves_small_output_and_failed_exit() {
    let (wire, outcome) = foreground_wire_result("printf out; printf err >&2", None).await;
    assert_eq!(wire, "stdout:\nout\nstderr:\nerr");
    assert!(matches!(outcome, hull_core::ToolOutcome::Success { .. }));
    let (wire, outcome) = foreground_wire_result("printf failed >&2; exit 2", None).await;
    assert!(wire.contains("task_id"), "failed output has a continuation");
    assert!(
        matches!(outcome, hull_core::ToolOutcome::Error { code, .. } if code == "process_exit_2")
    );
}

#[tokio::test]
async fn timed_out_foreground_keeps_its_error_and_discloses_output_cursor() {
    let (wire, outcome) = foreground_wire_result("printf before; sleep 30", Some(1)).await;
    assert!(wire.contains("before"));
    assert!(wire.contains("task_id"));
    assert!(
        matches!(outcome, hull_core::ToolOutcome::Error { code, .. } if code == "process_timeout")
    );
}

async fn scripted_shell_runtime(
    root: &std::path::Path,
    project: ProjectId,
    provider: &Arc<ScriptedProvider>,
) -> Runtime {
    let project_root = root.join("project");
    std::fs::create_dir(&project_root).unwrap();
    let provider_id = ProviderId::from("scripted");
    let route = RouteId::from("scripted");
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = Runtime::new_with_tools(
        hull_store::Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_shell()],
        Some(environment),
    )
    .unwrap();
    runtime
        .create_project(CommandId::new(), project, "Project".into(), project_root)
        .await
        .unwrap();
    runtime
}

#[tokio::test]
async fn cancelling_foreground_shell_finishes_without_replaying_its_command() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell-1",
            "shell",
            json!({"project_id":project,"action":"run","command":"printf output; printf x >> execution-count; exec /bin/sleep 30"}),
        ),
        text_turn("done"),
    ]));
    let runtime = scripted_shell_runtime(root.path(), project, &provider).await;
    let route = RouteId::from("scripted");
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Run shell".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run,
                work: None,
                route,
                max_output_tokens: Some(512),
            },
        })
        .await
        .unwrap();
    crate::eventually(
        Duration::from_secs(10),
        "shell must start before cancellation",
        || project_root.join("execution-count").exists(),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(15), runtime.cancel(run))
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.wait_for_completion().await.is_err());
    assert_eq!(
        std::fs::read_to_string(project_root.join("execution-count")).unwrap(),
        "x"
    );
    assert_eq!(provider.request_count(), 1);
    assert_eq!(
        runtime.run_record(None, run).await.unwrap().unwrap().state,
        hull_core::RunState::Cancelled
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
