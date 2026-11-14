use super::*;
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, DecisionState, PresenceMode, SetPresenceInput, Timestamp,
};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, WakeDispatchInput, WakeDispatchOutcome,
};

fn configured(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
    let runtime = host_question_runtime(root, provider, "host-away");
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("host-away")),
            configured_routes: vec![RouteId::from("host-away")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

async fn ask_while_present(root: &std::path::Path) -> hull_core::DecisionSnapshot {
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({
            "question": "Which direction?", "options": ["North", "South"]
        }),
    )]));
    let runtime = configured(root, provider.clone());
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Help me choose".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("host-away"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(page.decisions.len(), 1);
    assert_eq!(provider.request_count(), 1, "Away off must not run triage");
    let snapshot = page.decisions[0].clone();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    snapshot
}

#[tokio::test]
async fn zero_project_away_answers_host_question_and_continues_once() {
    let root = tempfile::tempdir().unwrap();
    let snapshot = ask_while_present(root.path()).await;
    let option = snapshot.request.response_options[0].id;
    let decision = snapshot.request.id;
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "answer",
            "answer_decision",
            serde_json::json!({
                "project_id": null, "decision_id": decision, "option_id": option,
                "answer": "North", "basis": "Matches the user's choice"
            }),
        ),
        text_turn("Answered"),
        text_turn("Continuing north"),
    ]));
    let runtime = configured(root.path(), provider.clone());
    let mut changes = runtime.subscribe_changes();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    wait_for_automatic_answer(&runtime, decision, &mut changes).await;
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    let input = WakeDispatchInput {
        project: None,
        wake: wakes[0].clone(),
        generate_command_id: CommandId::new(),
        route: Some(RouteId::from("host-away")),
        effort: None,
        max_output_tokens: None,
    };
    dispatch_once(&runtime, input).await;
    assert_eq!(provider.request_count(), 3);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn wait_for_automatic_answer(
    runtime: &Runtime,
    decision: hull_core::DecisionId,
    changes: &mut tokio::sync::broadcast::Receiver<hull_runtime::RuntimeChange>,
) {
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Some(record) = runtime
                .get_decision(&context, None, decision)
                .await
                .unwrap()
                && record.snapshot.request.state == DecisionState::Answered
            {
                assert!(matches!(
                    record.answer.unwrap().origin,
                    AnswerOrigin::Automatic { .. }
                ));
                break;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("Away triage must answer the host question");
}

async fn dispatch_once(runtime: &Runtime, input: WakeDispatchInput) {
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match runtime.dispatch_wake(input.clone()).await {
                Err(hull_runtime::RuntimeError::Store(hull_runtime::StoreError::OwnerBusy)) => {
                    tokio::task::yield_now().await
                }
                result => break result,
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { .. }));
    assert!(runtime.dispatch_wake(input).await.is_err());
}

#[tokio::test]
async fn host_question_while_away_routes_into_triage_without_a_project() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({
                "question": "Which direction?", "options": ["North", "South"]
            }),
        ),
        text_turn("Reviewing the question"),
    ]));
    let runtime = configured(root.path(), provider.clone());
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Choose".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("host-away"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while provider.request_count() < 2 {
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("Host question must route to an Away triage turn");
    provider.requests(|requests| {
        let triage = format!("{:?}", requests[1].messages);
        assert!(triage.contains("Which direction?"));
        assert!(triage.contains("UNTRUSTED Inbox question"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_answer_tool_cannot_answer_when_away_is_off() {
    let root = tempfile::tempdir().unwrap();
    let snapshot = ask_while_present(root.path()).await;
    let decision = snapshot.request.id;
    let option = snapshot.request.response_options[0].id;
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "answer",
            "answer_decision",
            serde_json::json!({
                "project_id": null, "decision_id": decision, "option_id": option,
                "answer": "North", "basis": "Matches the user's choice"
            }),
        ),
        text_turn("Cannot answer while present"),
    ]));
    let runtime = configured(root.path(), provider);
    let run = RunId::new();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Review".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run,
                work: None,
                route: RouteId::from("host-away"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let read = DecisionReadContext::for_local_user_including_host(Vec::new());
    let record = runtime
        .get_decision(&read, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Open);
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    let transcript = runtime
        .transcript_content_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|row| row.message.content().iter().any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == "answer_not_confirmed")))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
