use hull_core::{ContentBlock, Message, MessageId, Role, RunId, ToolOutcome};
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
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "List projects".into(),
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
    {
        Ok(delivery) => delivery.wait_for_completion().await,
        Err(error) => Err(error),
    };
    let page = runtime
        .transcript_content_page(None, run, None, 100, 65536)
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
    let root = tempfile::tempdir().unwrap();
    let server = fixture(root.path(), "PreToolUse", "exit 2", 2);
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { .. }))));
    server.join().unwrap();
}

#[tokio::test]
async fn vetoed_host_tool_never_publishes_activity() {
    let root = tempfile::tempdir().unwrap();
    let server = fixture(root.path(), "PreToolUse", "exit 2", 2);
    let opened = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap();
    let runtime = opened.runtime;
    let run = RunId::new();
    let activity = runtime.prepare_tool_activity(run).unwrap();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "List projects".into(),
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
    let snapshot = activity.snapshot();
    assert_eq!(snapshot.phase, hull_runtime::ToolActivityPhase::Finished);
    assert_eq!(snapshot.description, None);
    // Only the terminal transition was published, so no active label preceded the veto.
    assert_eq!(snapshot.sequence, 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn host_response_runs_user_stop_hook() {
    let root = tempfile::tempdir().unwrap();
    let server = fixture(root.path(), "Stop", "exit 0", 2);
    let settings = root.path().join("home/.claude");
    std::fs::create_dir_all(&settings).unwrap();
    let marker = root.path().join("stop-ran");
    let command = format!("cat >/dev/null; touch '{}'", marker.display());
    std::fs::write(
        settings.join("settings.json"),
        serde_json::to_vec(&serde_json::json!({
            "hooks": {"Stop": [{"hooks":[{"type":"command", "command":command}]}]}
        }))
        .unwrap(),
    )
    .unwrap();
    let (result, _) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(marker.exists(), "host Stop hook must run");
    server.join().unwrap();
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
async fn host_hook_uses_captured_home_and_canonical_data_directory() {
    let root = tempfile::tempdir().unwrap();
    let command = format!(
        "test \"$HOME\" = '{}' && test \"$PWD\" = '{}' || exit 2",
        root.path().join("home").display(),
        root.path().canonicalize().unwrap().display()
    );
    let server = fixture(root.path(), "PreToolUse", &command, 2);
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. })
    )));
    server.join().unwrap();
}

#[tokio::test]
async fn host_does_not_load_project_hooks_from_its_working_directory() {
    let root = tempfile::tempdir().unwrap();
    let project_settings = root.path().join(".claude");
    std::fs::create_dir_all(&project_settings).unwrap();
    std::fs::write(project_settings.join("settings.json"), serde_json::to_vec(&serde_json::json!({
        "hooks": {"PreToolUse": [{"matcher":"list_projects", "hooks":[{"type":"command", "command":"exit 2"}]}]}
    })).unwrap()).unwrap();
    let server = fixture(root.path(), "PreToolUse", "exit 0", 2);
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))));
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
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "List projects".into(),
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
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(!transcript.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn user_post_tool_error_keeps_host_tool_result() {
    let root = tempfile::tempdir().unwrap();
    let server = fixture(root.path(), "PostToolUse", "exit 9", 2);
    let (_result, messages) = run(root.path(), RunId::new()).await;
    assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. }))));
    assert!(messages.iter().filter(|message| message.role() == Role::HookNote).flat_map(Message::content).any(|block| matches!(block, ContentBlock::Text { text } if text.contains("PostToolUse") && text.contains("failed"))));
    server.join().unwrap();
}
