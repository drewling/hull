use super::*;
use hull_core::{Actor, AwayIntervalId, DecisionId, PresenceMode, SetPresenceInput, Timestamp};
use hull_runtime::{DecisionReadContext, WakeDispatchInput};
use serde_json::{Value, json};

fn triage_json(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) if text.contains("UNTRUSTED Inbox question") => text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|value| value.get("decision_id").is_some()),
        Value::Array(items) => items.iter().find_map(triage_json),
        Value::Object(items) => items.values().find_map(triage_json),
        _ => None,
    }
}

fn tool_event(name: &str, arguments: &Value) -> String {
    let event = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":name,"arguments":arguments.to_string()}}]}}]});
    format!(
        "data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    )
}

fn dynamic_server(root: &std::path::Path, requests: usize) -> std::thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    std::fs::write(root.join("provider-routes.json"), serde_json::to_vec(&json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "model":"test"}]
    })).unwrap()).unwrap();
    std::thread::spawn(move || {
        for index in 0..requests {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 4096];
            let request = loop {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&bytes);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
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
                    if body.len() >= length {
                        break serde_json::from_str::<Value>(body).unwrap();
                    }
                }
            };
            let body = match index {
                0 => tool_event("hull_70726f6a6563742e61736b5f75736572", &json!({"question":"Which direction?","options":["North","South"]})),
                1 => {
                    let question = triage_json(&request).expect("triage request contains actual decision IDs");
                    tool_event("answer_decision", &json!({"project_id":null,"decision_id":question["decision_id"],
                        "option_id":question["options"][0]["id"],"answer":"North","basis":"User preference"}))
                }
                _ => "data: {\"choices\":[{\"delta\":{\"content\":\"continued\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
            };
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    })
}

async fn ask_while_away(runtime: &hull_runtime::Runtime) -> DecisionId {
    let source = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Choose".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: source,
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
        .transcript_content_page(None, source, None, 100, 65536)
        .await
        .unwrap();
    transcript
        .blocks
        .iter()
        .flat_map(|row| row.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "project.ask_user" => {
                Some(DecisionId::from_uuid(call.id().as_uuid()))
            }
            _ => None,
        })
        .unwrap()
}

async fn assert_answer_and_continuation(
    runtime: &hull_runtime::Runtime,
    decision: DecisionId,
    changes: &mut tokio::sync::broadcast::Receiver<hull_runtime::RuntimeChange>,
) {
    super::super::hull_lead_acceptance::host_away::wait_for_automatic_answer(
        runtime, decision, changes,
    )
    .await;
    let read = DecisionReadContext::for_local_user_including_host(Vec::new());
    let answer = runtime
        .get_decision(&read, None, decision)
        .await
        .unwrap()
        .unwrap()
        .answer
        .unwrap();
    assert!(matches!(
        answer.origin,
        hull_core::AnswerOrigin::Automatic { .. }
    ));
    assert_eq!(answer.note.as_deref(), Some("User preference"));
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    let input = WakeDispatchInput {
        project: None,
        wake: wakes[0].clone(),
        route: Some(RouteId::from("local")),
        effort: None,
        max_output_tokens: None,
    };
    super::super::hull_lead_acceptance::host_away::dispatch_once(runtime, input).await;
    let continuation = runtime
        .latest_run_for_seat(None, runtime.hull_seat_id())
        .await
        .unwrap()
        .unwrap();
    let transcript = runtime
        .transcript_content_page(None, continuation, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|row| {
        row.message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::Text { text } if text == "continued"))
    }));
}

async fn assert_post_hook_keeps_question_manually_answerable(command: &str) {
    let root = tempfile::tempdir().unwrap();
    let server = dynamic_server(root.path(), 1);
    std::fs::write(
        root.path().join("hooks.json"),
        serde_json::to_vec(&json!({
            "hooks": {"PostToolUse": [{"matcher":"project.ask_user", "hooks":[{"type":"command", "command":command}]}]}
        }))
        .unwrap(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let decision = ask_while_away(&runtime).await;
    let read = DecisionReadContext::for_local_user_including_host(Vec::new());
    let record = runtime
        .get_decision(&read, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert!(record.answer.is_none());
    assert!(record.snapshot.away_triage.is_none());
    assert_eq!(
        record.snapshot.request.state,
        hull_core::DecisionState::Open
    );
    let run = runtime
        .latest_run_for_seat(None, runtime.hull_seat_id())
        .await
        .unwrap()
        .unwrap();
    let transcript = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|row| {
        row.message.content().iter().any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. })
    ))
    }));
    assert!(
        transcript
            .blocks
            .iter()
            .any(|row| row.message.role() == Role::HookNote)
    );
    let option = &record.snapshot.request.response_options[0];
    runtime
        .answer_decision(hull_runtime::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                command: hull_core::CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(hull_core::WakeId::new()),
        })
        .await
        .unwrap();
    assert!(
        runtime
            .get_decision(&read, None, decision)
            .await
            .unwrap()
            .unwrap()
            .answer
            .is_some()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn failed_post_tool_hook_keeps_away_question_manually_answerable() {
    assert_post_hook_keeps_question_manually_answerable("exit 9").await;
}

#[tokio::test]
async fn malformed_post_tool_hook_keeps_away_question_manually_answerable() {
    assert_post_hook_keeps_question_manually_answerable("printf null").await;
}

#[tokio::test]
async fn successful_post_tool_hook_allows_away_triage() {
    let root = tempfile::tempdir().unwrap();
    let server = dynamic_server(root.path(), 4);
    std::fs::write(
        root.path().join("hooks.json"),
        serde_json::to_vec(&json!({
            "hooks": {"PostToolUse": [{"matcher":"project.ask_user", "hooks":[{"type":"command", "command":"true"}]}]}
        }))
        .unwrap(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let mut changes = runtime.subscribe_changes();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let decision = ask_while_away(&runtime).await;
    assert_answer_and_continuation(&runtime, decision, &mut changes).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn question_asked_while_away_is_automatically_answered_and_continued_once() {
    let root = tempfile::tempdir().unwrap();
    let server = dynamic_server(root.path(), 4);
    let runtime = open_project_free_host_runtime(root.path(), environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let mut changes = runtime.subscribe_changes();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let decision = ask_while_away(&runtime).await;
    assert_answer_and_continuation(&runtime, decision, &mut changes).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    server.join().unwrap();
}
