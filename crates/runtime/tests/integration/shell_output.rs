use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

use hull_core::{CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId};
use hull_providers::RouteId;
use hull_runtime::{DeliverSeatMessageInput, SeatMessageExecution, ShutdownMode};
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
    let output = server.join().unwrap();
    assert!(output.contains("START🦀"));
    assert!(output.contains("END"));
    assert_eq!(output.bytes().filter(|byte| *byte == b'x').count(), 100000);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
