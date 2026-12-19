use hull_core::{ContentBlock, Message, Role, RunId, ToolOutcome};
use hull_providers::RouteId;
use hull_runtime::{
    DeliverSeatMessageInput, SeatMessageExecution, ShutdownMode, open_project_free_host_runtime,
};
mod away_dynamic;
mod away_transform;
mod rename_scope;

use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

async fn environment(root: &std::path::Path) -> hull_runtime::ShellEnvironment {
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), home.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

fn fixture(
    root: &std::path::Path,
    hook_event: &str,
    command: &str,
    turns: usize,
) -> std::thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    std::fs::write(root.join("provider-routes.json"), serde_json::to_vec(&serde_json::json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "model":"test"}]
    })).unwrap()).unwrap();
    std::fs::write(root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks":{(hook_event):[{"matcher":"list_projects","hooks":[{"type":"command","command":command}]}]}
    })).unwrap()).unwrap();
    std::thread::spawn(move || {
        for body in [
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"list_projects\",\"arguments\":\"{}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ].into_iter().take(turns) {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0_u8;4096];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&bytes);
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok()).unwrap_or(0);
                    if rest.len() >= length { break; }
                }
            }
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    })
}

async fn run(root: &std::path::Path, run: RunId) -> (RuntimeResult, Vec<hull_core::Message>) {
    let opened = open_project_free_host_runtime(root, environment(root).await)
        .await
        .unwrap();
    let runtime = opened.runtime;
    let result = match runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, "List projects"),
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
    {
        Ok(delivery) => delivery.wait_for_completion().await,
        Err(error) => Err(error),
    };
    let page = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    let messages = page.blocks.into_iter().map(|block| block.message).collect();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (
        result.map(|_| ()).map_err(|error| error.to_string()),
        messages,
    )
}
type RuntimeResult = Result<(), String>;

#[tokio::test]
async fn user_pre_tool_veto_prevents_host_tool_dispatch() {
    for matcher in ["list_projects", "list_*", "*"] {
        let root = tempfile::tempdir().unwrap();
        let server = fixture(root.path(), "PreToolUse", "exit 2", 2);
        let path = root.path().join("hooks.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["hooks"]["PreToolUse"][0]["matcher"] = matcher.into();
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
        let (result, messages) = run(root.path(), RunId::new()).await;
        assert!(result.is_ok(), "{result:?}");
        assert!(
            messages
                .iter()
                .filter(|message| matches!(message.role(), Role::Assistant | Role::User))
                .all(|message| message
                    .path_context()
                    .is_some_and(|context| context.working_directory == root.path().join("home")))
        );
        assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. }))), "{matcher}");
        server.join().unwrap();
    }
}

#[tokio::test]
async fn host_loads_hooks_from_captured_user_home() {
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join("home/.claude");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("settings.json"), serde_json::to_vec(&serde_json::json!({
        "hooks": {"PreToolUse": [{"matcher":"list_projects", "hooks":[{"type":"command", "command":"exit 2"}]}]}
    })).unwrap()).unwrap();
    let server = fixture(root.path(), "PreToolUse", "exit 0", 2);
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. })
    )));
    server.join().unwrap();
}
#[tokio::test]
async fn cancelling_user_pre_tool_hook_prevents_host_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let marker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = marker.local_addr().unwrap().port();
    let command = format!("printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30");
    let server = fixture(root.path(), "PreToolUse", &command, 1);
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let run = RunId::new();
    let sending = runtime.clone();
    let task = tokio::spawn(async move {
        let delivery = sending
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat: sending.hull_seat_id(),
                    message: Message::from_text(Role::User, "List projects"),
                    execution: SeatMessageExecution {
                        run,
                        work: None,
                        route: RouteId::from("local"),
                        max_output_tokens: Some(64),
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await?;
        delivery.wait_for_completion().await
    });
    tokio::time::timeout(Duration::from_secs(5), marker.accept())
        .await
        .expect("user hook must start")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), runtime.cancel(run))
        .await
        .unwrap()
        .unwrap();
    assert!(task.await.unwrap().is_err());
    let transcript = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(!transcript.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}
