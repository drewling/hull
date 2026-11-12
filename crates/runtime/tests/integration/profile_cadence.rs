use std::sync::Arc;
use std::time::Duration;

use hull_core::{
    Actor, AnswerOrigin, BlockedWorkContext, CommandId, DecisionAnswer, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, ProjectId, Scope, SeatId,
    Timestamp,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, HostProviderRouteSettings,
    ProviderRegistration, Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use tokio::sync::Notify;

#[tokio::test]
async fn eight_user_answers_start_one_bounded_background_rewrite() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Favors reversible changes")])
            .with_gate(started.clone(), release.clone()),
    );
    let provider_id = ProviderId::from("cadence-provider");
    let route = RouteId::from("cadence-route");
    let runtime = Runtime::new(
        store.clone(),
        root.path().join("artifacts"),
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
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Profile".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime.start_routine_scheduler().unwrap();
    for index in 0..8 {
        let answer = create_question(&store, project, seat);
        runtime.answer_decision(answer).await.unwrap();
        if index == 6 {
            assert_eq!(runtime.user_profile().await.unwrap().new_evidence_count, 7);
            assert_eq!(provider.request_count(), 0);
        }
    }
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("eighth answer should start the rewrite");
    assert_eq!(provider.request_count(), 1);
    provider.requests(|requests| {
        assert!(requests[0].tools.is_empty());
        assert_eq!(requests[0].max_output_tokens, Some(2048));
    });
    tokio::time::timeout(
        Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::CancelActive),
    )
    .await
    .unwrap()
    .unwrap();
    let profile = store.user_profile().unwrap();
    assert_eq!(profile.new_evidence_count, 8);
    assert!(profile.rewrite_required);
    assert!(profile.text.is_empty());
}

pub(super) fn seed_profile(
    store: &Store,
    root: &std::path::Path,
    text: &str,
) -> (ProjectId, SeatId, hull_core::EventId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Profile fixture", root)
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(store, project, seat))
        .unwrap();
    let snapshot = store.user_profile().unwrap();
    let evidence = snapshot.evidence[0].id;
    store
        .commit_profile_rewrite(snapshot.revision, text.to_owned())
        .unwrap();
    (project, seat, evidence)
}

pub(super) fn create_question(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
) -> AnswerDecisionInput {
    let now = Timestamp::now();
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: Scope::of_project(project),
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
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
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
            expected_revision: DecisionRevision::new(2).unwrap(),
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
