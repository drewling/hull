use super::*;
use hull_core::{
    Actor, DecisionHopState, DecisionQuestionKind, DecisionResponseKind, DecisionRouteHop, Scope,
    SeatId, Timestamp,
};
use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput};

fn approval_request(
    project: hull_core::ProjectId,
    seat: SeatId,
) -> (
    hull_core::DecisionRequest,
    hull_runtime::AnswerDecisionInput,
) {
    let (mut snapshot, mut answer) = crate::decisions::test_support::fixture();
    snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
    snapshot.request.origin.requester = seat;
    snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
    snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
    snapshot.request.response_options[0].label = "Approve".into();
    snapshot.request.route = vec![
        DecisionRouteHop {
            holder: Actor::Seat(seat),
            entered_at: Timestamp::now(),
            state: DecisionHopState::Current,
        },
        DecisionRouteHop {
            holder: Actor::User,
            entered_at: Timestamp::now(),
            state: DecisionHopState::Waiting,
        },
    ];
    answer.answer.payload = hull_core::DecisionResponsePayload::Approve;
    (snapshot.request, answer)
}

fn retry_real_question(
    runtime: &hull_runtime::Runtime,
    executor: &tokio::runtime::Runtime,
    context: &hull_runtime::DecisionReadContext,
    project: hull_core::ProjectId,
    decision: DecisionId,
) {
    let snapshot = executor
        .block_on(runtime.get_decision(context, Some(project), decision))
        .unwrap()
        .unwrap()
        .snapshot;
    executor
        .block_on(runtime.retry_away_triage(
            context,
            Some(project),
            decision,
            AwayTriageRetry {
                command: CommandId::new(),
                expected_revision: snapshot.request.revision,
                expected: AwayTriageExpectation::Unattributed,
            },
        ))
        .unwrap();
}

async fn assert_answer_invalidates_confirmation(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<DecisionsView>,
    runtime: &hull_runtime::Runtime,
    executor: &tokio::runtime::Runtime,
    answer: hull_runtime::AnswerDecisionInput,
) {
    let decision = answer.answer.decision;
    let project = window.update(|_, cx| {
        view.read(cx)
            .state
            .selected()
            .unwrap()
            .request
            .scope
            .project()
            .unwrap()
    });
    executor.block_on(runtime.answer_decision(answer)).unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[decision], window, cx)
        })
    });
    window
        .condition(view, |view, _| {
            view.confirmation.is_none() && !view.state.answer_in_flight
        })
        .await;
    let context = hull_runtime::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let record = executor
        .block_on(runtime.get_decision(&context, Some(project), decision))
        .unwrap()
        .unwrap();
    assert_eq!(
        record.snapshot.request.state,
        hull_core::DecisionState::Answered
    );
}

async fn assert_confirmation_reconciliation(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<DecisionsView>,
    runtime: &hull_runtime::Runtime,
    executor: &tokio::runtime::Runtime,
    answer: hull_runtime::AnswerDecisionInput,
) {
    let decision = answer.answer.decision;
    window
        .condition(view, |view, _| {
            view.state.selected == Some(decision) && view.state.can_answer()
        })
        .await;
    window.update(|window, cx| view.read(cx).row_focus_handle.clone().focus(window, cx));
    window.simulate_keystrokes("enter");
    assert!(window.update(|_, cx| view.read(cx).confirmation.is_some()));
    let project = window.update(|_, cx| {
        view.read(cx)
            .state
            .selected()
            .unwrap()
            .request
            .scope
            .project()
            .unwrap()
    });
    let context = hull_runtime::DecisionReadContext::for_local_user(vec![project]).unwrap();
    retry_real_question(runtime, executor, &context, project, decision);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[decision], window, cx)
        })
    });
    window
        .condition(view, |view, _| {
            view.state.can_answer()
                && view
                    .state
                    .selected()
                    .is_some_and(|row| matches!(row.away_triage, Some(AwayTriage::Claimed { .. })))
        })
        .await;
    assert!(
        window.update(|_, cx| view.read(cx).confirmation.is_some()),
        "triage-only update preserves confirmation"
    );
    assert_answer_invalidates_confirmation(window, view, runtime, executor, answer).await;
}

#[gpui::test]
async fn approval_survives_triage_only_update_but_not_a_real_answer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, store, runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let project = data.project();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        ))
        .unwrap();
    let (request, answer) = approval_request(project, seat);
    let decision = request.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: hull_core::DecisionRevision::FIRST,
            actor: Actor::Seat(seat),
            owner: Some(seat),
            user_override_reason: None,
        })
        .unwrap();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    assert_confirmation_reconciliation(window, &view, &runtime, &executor, answer).await;
}
