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

/// Serves `turns` model replies. With `changed_hooks`, the second reply calls the tool again
/// and the hooks file is replaced with that policy before it is sent.
fn fixture(
    root: &std::path::Path,
    hook_event: &str,
    command: &str,
    turns: usize,
    changed_hooks: Option<serde_json::Value>,
) -> std::thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    std::fs::write(root.join("provider-routes.json"), serde_json::to_vec(&serde_json::json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "model":"test"}]
    })).unwrap()).unwrap();
    std::fs::write(root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks":{(hook_event):[{"matcher":"list_projects","hooks":[{"type":"command","command":command}]}]}
    })).unwrap()).unwrap();
    let hook_path = root.join("hooks.json");
    std::thread::spawn(move || {
        let first_tool = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"list_projects\",\"arguments\":\"{}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";
        let second_tool = first_tool.replace("call_1", "call_2");
        let done = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        for index in 0..turns {
            let body = if index == 0 {
                first_tool
            } else if changed_hooks.is_some() && index == 1 {
                &second_tool
            } else {
                done
            };
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 4096];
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
            if let Some(hooks) = changed_hooks.as_ref().filter(|_| index == 1) {
                std::fs::write(&hook_path, serde_json::to_vec(hooks).unwrap()).unwrap();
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
                steer_busy: false,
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
    for (matcher, reason, expected) in [
        (
            "list_projects",
            "This path is blocked by policy.",
            "This path is blocked by policy.",
        ),
        (
            "list_*",
            "This path is blocked by policy.",
            "This path is blocked by policy.",
        ),
        (
            "*",
            "secret=do-not-disclose",
            "[redacted sensitive hook output]",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let server = fixture(
            root.path(),
            "PreToolUse",
            &format!("echo x >> \"$HOME/hook-calls\"; echo '{reason}' >&2; exit 2"),
            2,
            None,
        );
        let path = root.path().join("hooks.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["hooks"]["PreToolUse"][0]["matcher"] = matcher.into();
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
        let (result, messages) = run(root.path(), RunId::new()).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(root.path().join("home/hook-calls")).unwrap(),
            "x\n"
        );
        assert!(
            messages
                .iter()
                .filter(|message| matches!(message.role(), Role::Assistant | Role::User))
                .all(|message| message
                    .path_context()
                    .is_some_and(|context| context.working_directory == root.path().join("home")))
        );
        assert!(messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Denied { reason } if reason == expected))), "{matcher}");
        assert!(
            !messages
                .iter()
                .filter(|message| message.role() == Role::HookNote)
                .flat_map(Message::content)
                .any(
                    |block| matches!(block, ContentBlock::Text { text } if text.contains("failed"))
                )
        );
        server.join().unwrap();
    }
    // A prompt hook blocks the same way: its stderr is the reason, and no failure is noted.
    let root = tempfile::tempdir().unwrap();
    let server = fixture(
        root.path(),
        "UserPromptSubmit",
        "echo 'Prompts wait for review.' >&2; exit 2",
        0,
        None,
    );
    let path = root.path().join("hooks.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["hooks"]["UserPromptSubmit"][0]
        .as_object_mut()
        .unwrap()
        .remove("matcher");
    std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    let texts = messages
        .iter()
        .flat_map(|message| {
            message
                .content()
                .iter()
                .map(move |block| (message.role(), block))
        })
        .filter_map(|(role, block)| match block {
            ContentBlock::Text { text } => Some((role, text.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        texts
            .iter()
            .any(|(role, text)| *role == Role::Assistant
                && text.ends_with("Prompts wait for review.")),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|(role, text)| *role == Role::HookNote && text.contains("failed")),
        "{texts:?}"
    );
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
    let server = fixture(root.path(), "PreToolUse", "exit 0", 2, None);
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
    let server = fixture(root.path(), "PreToolUse", &command, 1, None);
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
                    steer_busy: false,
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

#[tokio::test]
async fn hook_policy_change_between_tool_calls_takes_effect() {
    let root = tempfile::tempdir().unwrap();
    let blocking = serde_json::json!({
        "hooks": {"PreToolUse": [{"matcher":"list_projects", "hooks":[{"type":"command", "command":"exit 2"}]}]}
    });
    let server = fixture(root.path(), "PreToolUse", "true", 3, Some(blocking));
    let (result, messages) = run(root.path(), RunId::new()).await;
    assert!(result.is_ok(), "{result:?}");
    let outcomes = messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(outcomes.len(), 2);
    assert!(matches!(outcomes[0], ToolOutcome::Success { .. }));
    assert!(matches!(outcomes[1], ToolOutcome::Denied { .. }));
    server.join().unwrap();
}
