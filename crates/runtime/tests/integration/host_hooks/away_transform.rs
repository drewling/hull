use super::*;
use hull_core::{
    Actor, AwayIntervalId, AwayPolicyRevision, DecisionResponseKind, PresenceMode, SetPresenceInput,
};
use hull_runtime::{DecisionReadContext, Store};

pub(super) fn serve_tool(
    root: &std::path::Path,
    arguments: serde_json::Value,
    name: &'static str,
) -> std::thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    std::fs::write(root.join("provider-routes.json"), serde_json::to_vec(&serde_json::json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "model":"test"}]
    })).unwrap()).unwrap();
    std::thread::spawn(move || {
        let event = serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_answer","type":"function","function":{"name":name,"arguments":arguments.to_string()}}]}}]});
        let bodies = [format!("data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"),
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into()];
        for body in bodies {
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
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    })
}

fn prepare_transform(
    root: &std::path::Path,
) -> (hull_core::DecisionId, std::thread::JoinHandle<()>) {
    let (decision, option) = super::super::hull_lead_acceptance::host_away::seed_host_approval(
        &root.join("hull.sqlite"),
        DecisionResponseKind::Reject,
    );
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
    drop(store);
    let arguments = serde_json::json!({"project_id":null,"decision_id":decision,"option_id":option,
        "answer":"Proceed","basis":"Original basis"});
    let mut transformed = arguments.clone();
    transformed["basis"] = serde_json::json!("Transformed basis");
    let hook_output = serde_json::json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":transformed}}).to_string();
    std::fs::write(root.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks":{"PreToolUse":[{"matcher":"answer_decision","hooks":[{"type":"command","command":format!("printf '%s' '{hook_output}'")}]}]}
    })).unwrap()).unwrap();
    (decision, serve_tool(root, arguments, "answer_decision"))
}

#[expect(
    clippy::too_many_lines,
    reason = "The test verifies one transformed answer cannot persist, resume, or bypass hook failure handling."
)]
#[tokio::test]
async fn transformed_host_answer_fails_closed_when_effective_input_is_not_durable() {
    let root = tempfile::tempdir().unwrap();
    let (decision, server) = prepare_transform(root.path());
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Answer the question".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("local"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let transcript = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(
        transcript
            .blocks
            .iter()
            .any(|block| block.message.role() == Role::HookNote)
    );
    let read = DecisionReadContext::for_local_user_including_host(Vec::new());
    let record = runtime
        .get_decision(&read, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert!(record.answer.is_none());
    assert!(transcript.blocks.iter().any(|block| block.message.content().iter().any(|item| matches!(item,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "unrecorded_hook_input")
    ))));
    assert!(
        runtime
            .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}
