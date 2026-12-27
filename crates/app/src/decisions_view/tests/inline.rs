use super::*;
use crate::runtime_data::test_support;
use hull_core::{DecisionActivityKind, DecisionState};

#[test]
fn leaving_failed_answer_unblocks_other_question_and_keeps_draft() {
    let (snapshot, input) = crate::decisions::test_support::fixture();
    let (other, _) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let other_id = other.request.id;
    let mut state = crate::decisions::InboxState::default();
    state.rows = vec![snapshot, other];
    state.selected = Some(decision);
    state.status = crate::decisions::InboxStatus::Ready;
    state.draft = "Keep this draft".into();
    assert!(state.begin_answer(input.clone()));
    assert!(state.finish_answer_with_status(input.answer.command, "Something went wrong.".into()));
    assert!(state.select(Some(other_id)));
    assert!(state.pending_answer.is_none());
    assert!(state.can_answer());
    assert!(state.select(Some(decision)));
    assert_eq!(state.draft, "Keep this draft");
}

#[gpui::test]
async fn answer_elsewhere_makes_inline_question_read_only_without_losing_the_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_scratch, _runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let input = test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let Some(hull_core::DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        ..
    }) = snapshot.source
    else {
        panic!("expected the real question tool source");
    };
    let wrong_data = data.clone();
    let (wrong_view, wrong_window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            wrong_data.host_data(),
            (Some(project), SeatId::new(), run, assistant_message, call),
            decision,
            window,
            cx,
        )
    });
    wrong_window
        .condition(&wrong_view, |view, _| view.notices.error.is_some())
        .await;
    wrong_window.update(|_, cx| assert!(!wrong_view.read(cx).state.can_answer()));
    let wrong_run_data = data.clone();
    let (wrong_run_view, wrong_run_window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            wrong_run_data.host_data(),
            (
                Some(project),
                seat,
                hull_core::RunId::new(),
                assistant_message,
                call,
            ),
            decision,
            window,
            cx,
        )
    });
    wrong_run_window
        .condition(&wrong_run_view, |view, _| view.notices.error.is_some())
        .await;
    wrong_run_window.update(|_, cx| assert!(!wrong_run_view.read(cx).state.can_answer()));
    let inline_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(
            inline_data.host_data(),
            (Some(project), seat, run, assistant_message, call),
            decision,
            window,
            cx,
        )
    });
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view._skeleton_deadline.is_none());
        assert!(view.load_task.is_none());
        assert!(view.state.rows.is_empty());
        view.editor.read(cx).focus_handle(cx).focus(window, cx);
    });
    window.simulate_input("My unsent custom answer");
    executor.block_on(data.answer_decision(input)).unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_inline_answer(cx)));
    window
        .condition(&view, |view, _| {
            view.state
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == DecisionState::Answered)
        })
        .await;
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert_eq!(view.state.draft, "My unsent custom answer");
        assert_eq!(
            view.editor.read(cx).value().as_str(),
            "My unsent custom answer"
        );
        let focus = view.focus_handle.clone();
        focus.focus(window, cx);
    });
    // The finished card is Inbox's: the answer in its own panel.
    window
        .condition(&view, |view, _| view.recorded_answer.is_some())
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("inbox-given-answer").is_some());
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| assert!(view.read(cx).state.pending_answer.is_none()));
    let history = executor
        .block_on(data.load_decision_history(vec![project], project, decision, None))
        .unwrap();
    assert_eq!(
        history
            .items
            .iter()
            .filter(|item| item.kind == DecisionActivityKind::Answered)
            .count(),
        1
    );
}

#[test]
fn a_typed_answer_shows_for_a_question_asked_without_options() {
    let (mut snapshot, input) = crate::decisions::test_support::fixture();
    let mut answer = input.answer;
    answer.payload = hull_core::DecisionResponsePayload::Choose {
        value: hull_core::DecisionValue::Text("North".into()),
    };
    snapshot.request.response_options.clear();
    assert_eq!(
        super::super::correction::answer_text(&snapshot.request, &answer).as_deref(),
        Some("North")
    );
}
