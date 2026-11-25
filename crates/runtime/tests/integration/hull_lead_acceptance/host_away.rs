use super::*;
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, DecisionState, PresenceMode, SetPresenceInput, Timestamp,
};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, WakeDispatchInput, WakeDispatchOutcome,
};

pub(super) fn configured(root: &std::path::Path, provider: Arc<ScriptedProvider>) -> Runtime {
    configured_with_default(root, provider, "host-away")
}

fn configured_with_default(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
    default_route: &str,
) -> Runtime {
    let (route, provider_id) = route("host-away");
    let mut alternate = route.clone();
    alternate.id = RouteId::from("host-away-alternate");
    let runtime = Runtime::new(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route, alternate],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from(default_route)),
            configured_routes: vec![
                RouteId::from("host-away"),
                RouteId::from("host-away-alternate"),
            ],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

async fn send_host_message(runtime: &Runtime, run: RunId, text: &str) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("host-away"),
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
}

pub(super) async fn ask_while_present(root: &std::path::Path) -> hull_core::DecisionSnapshot {
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({
            "question": "Which direction?", "options": ["North", "South"]
        }),
    )]));
    let runtime = configured(root, provider.clone());
    send_host_message(&runtime, RunId::new(), "Help me choose").await;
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
#[expect(
    clippy::too_many_lines,
    reason = "Follow a waiting host question through Drain, restart, and continuation."
)]
async fn admitted_away_answer_survives_drain_and_continues_after_restart() {
    let root = tempfile::tempdir().unwrap();
    // This helper asserts Away off leaves the question waiting without triage.
    let snapshot = ask_while_present(root.path()).await;
    let decision = snapshot.request.id;
    let option = snapshot.request.response_options[0].id;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": null, "decision_id": decision, "option_id": option,
                    "answer": "North", "basis": "Matches the user's choice"
                }),
            ),
            text_turn("Answered"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = configured(root.path(), provider.clone());
    set_away(&runtime).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    assert!(matches!(
        runtime.get_decision(&context, None, decision).await,
        Err(hull_runtime::RuntimeError::ShuttingDown)
    ));
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    provider.requests(|requests| assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("The decision was recorded"))))))));
    release.notify_one();
    shutdown.await.unwrap();
    let continuing = Arc::new(ScriptedProvider::new(vec![text_turn("Continuing north")]));
    let reopened = configured(root.path(), continuing.clone());
    let record = reopened
        .get_decision(&context, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Answered);
    assert!(matches!(
        record.answer.unwrap().origin,
        AnswerOrigin::Automatic { .. }
    ));
    let wakes = reopened
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    dispatch_once(
        &reopened,
        WakeDispatchInput {
            project: None,
            wake: wakes[0].clone(),
            route: Some(RouteId::from("host-away")),
            effort: None,
            max_output_tokens: None,
        },
    )
    .await;
    assert_eq!(continuing.request_count(), 1);
    continuing
        .requests(|requests| assert!(format!("{:?}", requests[0].messages).contains("North")));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The Away answer and its selected-route continuation form one scenario."
)]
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
    let interval = AwayIntervalId::new();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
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
    let seat = runtime.hull_seat_id();
    let current = runtime
        .seat_model_selection(None, seat)
        .await
        .unwrap()
        .selection;
    runtime
        .request_seat_model_change(
            None,
            seat,
            current.revision,
            hull_core::SeatModelTarget::Explicit(
                hull_core::SeatModelRoute::new("host-away-alternate").unwrap(),
            ),
        )
        .await
        .unwrap();
    let existing = runtime.seat_transcript_runs(None, seat).await.unwrap();
    let input = WakeDispatchInput {
        project: None,
        wake: wakes[0].clone(),
        route: Some(RouteId::from("host-away")),
        effort: None,
        max_output_tokens: None,
    };
    dispatch_once(&runtime, input).await;
    let after = runtime.seat_transcript_runs(None, seat).await.unwrap();
    assert_eq!(after.len(), existing.len() + 1, "one continuation run");
    let continuation = after
        .iter()
        .find(|run| !existing.iter().any(|old| old.run == run.run))
        .unwrap();
    assert_eq!(
        runtime
            .run_record(None, continuation.run)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "host-away-alternate"
    );
    assert_eq!(provider.request_count(), 3);
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    assert!(
        runtime
            .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
            .await
            .unwrap()
            .decisions
            .is_empty()
    );
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .await
        .unwrap();
    let briefing = runtime.away_briefing(&context, interval).await.unwrap();
    let items = briefing
        .items
        .iter()
        .filter(|item| item.decision == Some(decision))
        .collect::<Vec<_>>();
    assert_eq!(
        items.len(),
        1,
        "the briefing reports the answered question once"
    );
    let item = items[0];
    assert_eq!(item.project, None);
    assert_eq!(item.kind, hull_core::BriefingKind::DecisionAnswered);
    assert_eq!(item.summary.as_deref(), Some("Which direction?"));
    assert_eq!(item.detail.as_deref(), Some("North"));
    assert_eq!(item.reason.as_deref(), Some("Matches the user's choice"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise route pinning across Away answer, continuation, default change, and Runtime reopen."
)]
async fn away_wake_keeps_pinned_route_after_default_change_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let question = ask_while_present(root.path()).await;
    let decision = question.request.id;
    let option = question.request.response_options[0].id;
    let answering = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "answer-after-restart",
            "answer_decision",
            serde_json::json!({
                "project_id": null, "decision_id": decision, "option_id": option,
                "answer": "North", "basis": "Preserves the selected direction"
            }),
        ),
        text_turn("The answer is saved."),
    ]));
    let runtime = configured(root.path(), answering);
    let seat = runtime.hull_seat_id();
    assert_eq!(
        runtime
            .seat_model_selection(None, seat)
            .await
            .unwrap()
            .selection
            .current,
        hull_core::SeatModelTarget::Explicit(hull_core::SeatModelRoute::new("host-away").unwrap())
    );
    let mut changes = runtime.subscribe_changes();
    set_away(&runtime).await;
    wait_for_automatic_answer(&runtime, decision, &mut changes).await;
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1, "the answer leaves one pending continuation");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let continuation = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Continued on the saved route.",
    )]));
    let reopened =
        configured_with_default(root.path(), continuation.clone(), "host-away-alternate");
    assert_eq!(
        reopened
            .seat_model_selection(None, seat)
            .await
            .unwrap()
            .selection
            .current,
        hull_core::SeatModelTarget::Explicit(hull_core::SeatModelRoute::new("host-away").unwrap())
    );
    dispatch_once(
        &reopened,
        WakeDispatchInput {
            project: None,
            wake: wakes[0].clone(),
            route: Some(RouteId::from("host-away-alternate")),
            effort: None,
            max_output_tokens: None,
        },
    )
    .await;
    let runs = reopened.seat_transcript_runs(None, seat).await.unwrap();
    let continuation_run = runs.last().unwrap();
    assert_eq!(
        reopened
            .run_record(None, continuation_run.run)
            .await
            .unwrap()
            .unwrap()
            .route_id,
        "host-away"
    );
    assert_eq!(continuation.request_count(), 1);
    assert!(
        reopened
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Race one public Away claim and follow its single continuation through Runtime."
)]
async fn competing_automatic_claims_for_one_question_produce_one_continuation() {
    let root = tempfile::tempdir().unwrap();
    let question = ask_while_present(root.path()).await;
    assert_eq!(question.away_triage, Some(hull_core::AwayTriage::Ready));
    let decision = question.request.id;
    let option = question.request.response_options[0].id;
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let policy = store.away_policy().unwrap();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
    let hull = store.hull_seat_id();
    let message = |text: &str| hull_store::PendingMessage {
        id: MessageId::new(),
        seat: hull,
        work: None,
        from_seat: hull,
        text: text.into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let first_message = message("first competing Away claim");
    let second_message = message("second competing Away claim");
    let first_id = first_message.id;
    let second_id = second_message.id;
    let claim = |message| hull_store::AwayTriageClaim {
        project: None,
        decision,
        message,
        mode: hull_store::AwayTriageClaimMode::Automatic {
            expected_revision: question.request.revision,
        },
    };
    let first_claim = claim(first_message);
    let second_claim = claim(second_message);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let first_barrier = barrier.clone();
    let first_store = store.clone();
    let first = tokio::task::spawn_blocking(move || {
        first_barrier.wait();
        first_store.claim_away_triage(first_claim)
    });
    let second_barrier = barrier.clone();
    let second_store = store.clone();
    let second = tokio::task::spawn_blocking(move || {
        second_barrier.wait();
        second_store.claim_away_triage(second_claim)
    });
    barrier.wait();
    let first = first.await.unwrap().unwrap();
    let second = second.await.unwrap().unwrap();
    let winner = match (first, second) {
        (Some(id), None) | (None, Some(id)) => id,
        _ => panic!("exactly one automatic claim must win"),
    };
    assert!(winner == first_id || winner == second_id);
    assert_eq!(store.pending_messages(None).unwrap().len(), 1);
    assert_eq!(
        store.next_pending_away_triage().unwrap().unwrap().id,
        winner
    );
    drop(store);

    let provider = std::sync::Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "answer",
            "answer_decision",
            serde_json::json!({
                "project_id": null, "decision_id": decision, "option_id": option,
                "answer": "North", "basis": "User preference"
            }),
        ),
        text_turn("Triage complete"),
        text_turn("Continued once"),
    ]));
    let runtime = configured(root.path(), provider.clone());
    let mut changes = runtime.subscribe_changes();
    wait_for_automatic_answer(&runtime, decision, &mut changes).await;
    let triage_run = runtime
        .latest_run_for_seat(None, hull)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let state = runtime
                .run_record(None, triage_run)
                .await
                .unwrap()
                .unwrap()
                .state;
            match state {
                hull_core::RunState::Completed => break,
                hull_core::RunState::Running => {
                    changes.recv().await.unwrap();
                }
                state => panic!("Away triage ended unexpectedly: {state:?}"),
            }
        }
    })
    .await
    .expect("Away triage run completes");
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    let wake_id = wakes[0].id;

    // The persisted completion can precede the detached turn's ActiveRunGuard drop.
    // Drain joins that turn; reopening keeps the pending wake available for one dispatch.
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(changes);
    drop(runtime);
    let runtime = configured(root.path(), provider.clone());
    let mut changes = runtime.subscribe_changes();
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake_id);
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project: None,
            wake: wakes[0].clone(),
            route: Some(RouteId::from("host-away")),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { .. }));
    let continuation = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let latest = runtime
                .latest_run_for_seat(None, hull)
                .await
                .unwrap()
                .unwrap();
            if latest != triage_run {
                let state = runtime
                    .run_record(None, latest)
                    .await
                    .unwrap()
                    .unwrap()
                    .state;
                match state {
                    hull_core::RunState::Completed => break latest,
                    hull_core::RunState::Running => {
                        changes.recv().await.unwrap();
                    }
                    state => panic!("continuation ended unexpectedly: {state:?}"),
                }
            } else {
                changes.recv().await.unwrap();
            }
        }
    })
    .await
    .expect("one continuation completes");
    let transcript = runtime
        .transcript_content_page(None, continuation, None, 100, 65_536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|row| {
        row.message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::Text { text } if text == "Continued once"))
    }));
    assert_eq!(provider.request_count(), 3);
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn set_away(runtime: &Runtime) {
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
}

pub(crate) async fn wait_for_automatic_answer(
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

pub(crate) async fn dispatch_once(runtime: &Runtime, input: WakeDispatchInput) {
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
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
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
            },
            tokio_util::sync::CancellationToken::new(),
        )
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
        assert!(triage.contains("even when uncertain"));
        assert!(triage.contains("state your reasoning and uncertainty"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn approval_request(
    seat: SeatId,
    decision: hull_core::DecisionId,
    option: hull_core::DecisionOptionId,
    kind: hull_core::DecisionResponseKind,
) -> hull_core::DecisionRequest {
    use hull_core::{
        BlockedWorkContext, DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind,
        DecisionRequest, DecisionRevision, DecisionRouteHop, DecisionScope, DecisionUrgency,
    };
    let now = Timestamp::now();
    DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: DecisionScope::Host,
        created_at: now,
        origin: DecisionOrigin {
            task: None,
            requester: seat,
        },
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
            state: DecisionHopState::Current,
        }],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: vec![],
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::ApproveAction,
        question: "Choose an action".into(),
        response_options: vec![DecisionOption {
            id: option,
            response: kind,
            label: "Proceed".into(),
            constraints: vec![],
        }],
        evidence: vec![],
        proposal: None,
        review_links: vec![],
    }
}

pub(crate) fn seed_host_approval(
    database: &std::path::Path,
    kind: hull_core::DecisionResponseKind,
) -> (hull_core::DecisionId, hull_core::DecisionOptionId) {
    use hull_core::{AttemptId, DecisionSource, ToolCall, ToolCallId};
    let store = Store::open(database).unwrap();
    let seat = store.hull_seat_id();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat,
            route_id: "host-away".into(),
            model: "scripted-model".into(),
        })
        .unwrap();
    let decision = hull_core::DecisionId::new();
    let option = hull_core::DecisionOptionId::new();
    let call = ToolCallId::from_uuid(decision.as_uuid());
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(call, "project.ask_user", serde_json::json!({}))
                .unwrap()
                .with_provider_call_id(hull_core::ProviderCallId::new("seed-question").unwrap()),
        )],
    );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    let request = approval_request(seat, decision, option, kind);
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            source: DecisionSource::ToolCall {
                run,
                attempt: AttemptId::FIRST,
                assistant_message: message.id(),
                call,
            },
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    finish_seed_run(&store, run, seat, call);
    (decision, option)
}

fn finish_seed_run(store: &Store, run: RunId, seat: SeatId, call: hull_core::ToolCallId) {
    store
        .append_transcript(
            run,
            hull_core::AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(hull_core::ToolResult::new(
                    call,
                    hull_core::ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: "Question recorded".into(),
                        }],
                    },
                ))],
            ),
        )
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, seat, None)
        .unwrap();
}

#[tokio::test]
async fn away_tool_accepts_each_valid_approval_response_kind() {
    use hull_core::{DecisionResponseKind, DecisionResponsePayload};
    for kind in [
        DecisionResponseKind::Approve,
        DecisionResponseKind::Reject,
        DecisionResponseKind::Defer,
    ] {
        let root = tempfile::tempdir().unwrap();
        let (decision, option) = seed_host_approval(&root.path().join("store.sqlite"), kind);
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn(
                "answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": null, "decision_id": decision, "option_id": option,
                    "answer": "Proceed", "basis": "User preference"
                }),
            ),
            text_turn("Answered"),
        ]));
        let runtime = configured(root.path(), provider);
        let mut changes = runtime.subscribe_changes();
        set_away(&runtime).await;
        let context = DecisionReadContext::for_local_user_including_host(Vec::new());
        runtime
            .retry_away_triage(
                &context,
                None,
                decision,
                hull_core::AwayTriageRetry {
                    command: CommandId::new(),
                    expected_revision: hull_core::DecisionRevision::FIRST,
                    expected: hull_core::AwayTriageExpectation::Unattributed,
                },
            )
            .await
            .unwrap();
        wait_for_automatic_answer(&runtime, decision, &mut changes).await;
        let answer = runtime
            .get_decision(&context, None, decision)
            .await
            .unwrap()
            .unwrap()
            .answer
            .unwrap();
        assert!(matches!(
            (kind, answer.payload),
            (
                DecisionResponseKind::Approve,
                DecisionResponsePayload::Approve
            ) | (
                DecisionResponseKind::Reject,
                DecisionResponsePayload::Reject { .. }
            ) | (
                DecisionResponseKind::Defer,
                DecisionResponsePayload::Defer { .. }
            )
        ));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn host_answer_tool_cannot_answer_when_away_is_off() {
    let root = tempfile::tempdir().unwrap();
    let snapshot = ask_while_present(root.path()).await;
    let decision = snapshot.request.id;
    let option = snapshot.request.response_options[0].id;
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": null, "decision_id": decision, "option_id": option,
                    "answer": "North", "basis": "Matches the user's choice"
                }),
            ),
            (
                "missing-scope",
                "answer_decision",
                serde_json::json!({
                    "decision_id": decision, "option_id": option,
                    "answer": "North", "basis": "Matches the user's choice"
                }),
            ),
        ]),
        text_turn("Cannot answer while present"),
    ]));
    let runtime = configured(root.path(), provider);
    let run = RunId::new();
    send_host_message(&runtime, run, "Review").await;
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
    for expected in ["answer_not_confirmed", "invalid_tool_arguments"] {
        assert!(transcript.blocks.iter().any(|row| row.message.content().iter().any(|block|
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == expected)))));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
