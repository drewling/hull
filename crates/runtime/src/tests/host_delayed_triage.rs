use crate::testing::{ScriptedProvider, text_turn, tool_turn};
use crate::{
    DecisionReadContext, DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration,
    Runtime, RuntimeError, SeatMessageExecution, ShutdownMode,
};
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, BlockedWorkContext, CommandId, ContentBlock,
    DecisionAnswer, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Message,
    MessageId, PresenceMode, ProjectId, Role, RunId, Scope, SeatId, SetPresenceInput, Timestamp,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_store::{AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, Store};
use std::sync::Arc;

fn spawn_busy_hull(
    runtime: Runtime,
    route: RouteId,
) -> tokio::task::JoinHandle<Result<(), RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat: runtime.hull_seat_id(),
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Keep Hull busy".into(),
                        }],
                    ),
                    execution: SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route,
                        max_output_tokens: None,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await?
            .wait_for_completion()
            .await
    })
}

fn delayed_host_provider(
    project: ProjectId,
    decision: hull_core::DecisionId,
    option: hull_core::DecisionOptionId,
    gates: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>),
    answer: &str,
) -> Arc<ScriptedProvider> {
    Arc::new(
        ScriptedProvider::new(vec![
            text_turn("The first turn finished"),
            tool_turn(
                "late-answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": project, "decision_id": decision, "option_id": option,
                    "answer": answer, "basis": "Looks reversible"
                }),
            ),
            text_turn("Left in Inbox"),
        ])
        .with_gate(gates.0, gates.1),
    )
}

async fn set_present_after_away(runtime: &Runtime) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Present,
            interval: policy.active_interval,
        })
        .await
        .unwrap();
}

async fn check_present_triage(
    host: &ScriptedProvider,
    started: &tokio::sync::Notify,
    release: &tokio::sync::Notify,
    decision: hull_core::DecisionId,
) {
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("queued triage reaches Hull");
    host.requests(|requests| {
        let text = format!("{:?}", requests[1].messages);
        assert!(text.contains(&decision.to_string()));
        assert!(!text.contains("Private profile preference"));
    });
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("rejected answer reaches Hull");
    host.requests(|requests| {
        assert!(format!("{:?}", requests[2].messages).contains("could not be confirmed"))
    });
    release.notify_one();
}

fn create_question(store: &Store, project: ProjectId, seat: SeatId) -> AnswerDecisionInput {
    let now = Timestamp::now();
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::of_project(project)),
        created_at: now,
        origin: DecisionOrigin {
            task: None,
            requester: seat,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: vec![],
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option?".into(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Keep".into(),
            constraints: vec![],
        }],
        evidence: vec![],
        proposal: None,
        review_links: vec![],
    };
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(seat),
            owner: Some(seat),
            user_override_reason: None,
        })
        .unwrap();
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep it reversible".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify pending retry, presence change and profile exclusion together."
)]
async fn delayed_away_triage_in_present_has_no_profile_and_cannot_answer() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Profile fixture", root.path())
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(&store, project, seat))
        .unwrap();
    store
        .commit_profile_rewrite(
            store.user_profile().unwrap().revision,
            "Private profile preference",
        )
        .unwrap();
    let input = create_question(&store, project, seat);
    drop(store);
    let decision = input.answer.decision;
    let option = input.answer.selected_option;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = delayed_host_provider(
        project,
        decision,
        option,
        (started.clone(), release.clone()),
        "Keep",
    );
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            RouteId::from("delayed-triage"),
            ProviderId::from("delayed-triage-provider"),
            "https://example.invalid",
            "scripted-model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("delayed-triage-provider"),
            name: "host".into(),
            adapter: host.clone(),
        }],
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("delayed-triage")),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let first = spawn_busy_hull(runtime.clone(), RouteId::from("delayed-triage"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let policy = runtime.away_policy().await.unwrap();
    let interval = AwayIntervalId::new();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .await
        .unwrap();
    // This source-less question has no reliable automatic triage association.
    assert!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .is_empty()
    );
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let revision = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap()
        .snapshot
        .request
        .revision;
    let retry = hull_core::AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: hull_core::AwayTriageExpectation::Unattributed,
    };
    let stale = hull_core::AwayTriageRetry {
        expected_revision: hull_core::DecisionRevision::FIRST,
        ..retry
    };
    assert_ne!(revision, stale.expected_revision);
    let error = runtime
        .retry_away_triage(&context, Some(project), decision, stale)
        .await
        .unwrap_err();
    assert!(error.is_revision_conflict());
    let message = runtime
        .retry_away_triage(&context, Some(project), decision, retry)
        .await
        .unwrap();
    assert_eq!(
        runtime
            .retry_away_triage(&context, Some(project), decision, retry)
            .await
            .unwrap(),
        message
    );
    assert_eq!(
        runtime
            .store_call(|store| store.next_pending_away_triage())
            .await
            .unwrap()
            .unwrap()
            .id,
        message
    );
    assert_eq!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .len(),
        1
    );
    set_present_after_away(&runtime).await;
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    check_present_triage(&host, &started, &release, decision).await;
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    let store = Store::open(&database).unwrap();
    let decision = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(
        decision.snapshot.request.state,
        hull_core::DecisionState::Open
    );
    assert!(
        store
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .is_empty()
    );
}
