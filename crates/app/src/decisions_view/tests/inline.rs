use super::*;
use crate::runtime_data::{RuntimeHostData, RuntimeProjectData, test_support};
use hull_core::{DecisionState, DomainEvent};
use hull_runtime::{Runtime, RuntimeCommand, Store};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follows the real editor, failed transport, late commit, and exact-command UI retry in one scenario."
)]
async fn inline_unknown_answer_keeps_draft_and_retries_the_same_committed_command(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("answers.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inline answers".into(),
            root: root.path().into(),
        }))
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Inline answers",
    );
    let input = test_support::create_routed_question(&data);
    let decision = input.answer.decision;
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new_inline(data.host_data(), Some(project), decision, window, cx)
    });
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("Keep this exact draft");
    executor.shutdown_background();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.answer_footer(cx);
            assert!(view.state.answer_in_flight);
            view.refresh_inline_projects(&[project], cx);
            assert!(view.inline_refresh_pending);
        });
    });
    window
        .condition(&view, |view, _| {
            view.state.can_retry_answer()
                && !view.inline_refresh_pending
                && view.direct_decision_loading.is_none()
        })
        .await;
    let pending = window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.draft, "Keep this exact draft");
        assert!(
            view.state
                .answer_status
                .as_deref()
                .unwrap()
                .contains("Couldn't confirm")
        );
        assert!(!view.state.can_answer());
        assert!(view.state.selected().is_some());
        view.state.pending_answer.clone().unwrap()
    });
    window.update(|window, cx| view.read(cx).focus_handle.clone().focus(window, cx));
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .state
                .pending_answer
                .as_ref()
                .unwrap()
                .answer
                .command,
            pending.answer.command
        );
    });
    let recovered = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = RuntimeHostData::for_test(
        runtime.clone(),
        recovered.handle().clone(),
        project,
        Default::default(),
    );
    recovered
        .block_on(runtime.answer_decision_with_learning(pending.clone()))
        .unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.data = data.clone();
            assert_eq!(
                view.state.pending_answer.as_ref().unwrap().answer.command,
                pending.answer.command
            );
            view.focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("r");
    window
        .condition(&view, |view, _| {
            view.state.pending_answer.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.state == DecisionState::Answered)
        })
        .await;
    let history = recovered
        .block_on(data.load_decision_history(vec![project], project, decision, None))
        .unwrap();
    let answers: Vec<_> = history
        .events
        .iter()
        .filter(|event| matches!(event.event, DomainEvent::DecisionAnswered { .. }))
        .collect();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].correlation, pending.answer.command);
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert!(!view.state.can_retry_answer());
        assert!(
            view.state.answer_confirmation.is_some(),
            "{:?}",
            view.state.answer_status
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The complete external-answer flow verifies the preserved draft"
)]
async fn answer_elsewhere_makes_inline_question_read_only_without_losing_the_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("external.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "External answer".into(),
            root: root.path().into(),
        }))
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "External answer",
    );
    let input = test_support::create_routed_question(&data);
    let decision = input.answer.decision;
    let host = data.host_data();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = DecisionsView::new_inline(host, None, decision, window, cx);
        view.refresh_inline_projects(&[project], cx);
        assert!(view.inline_refresh_pending);
        view
    });
    window
        .condition(&view, |view, _| {
            view.state.can_answer()
                && !view.inline_refresh_pending
                && view.direct_decision_loading.is_none()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view._clock.is_none());
        assert!(view.load_task.is_none());
        assert!(view.state.rows.is_empty());
        view.editor.read(cx).focus_handle(cx).focus(window, cx);
    });
    window.simulate_input("My unsent custom answer");
    executor.block_on(data.answer_decision(input)).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.direct_decision_target, Some((Some(project), decision)));
            view.refresh_inline_projects(&[ProjectId::new()], cx);
            assert!(view.direct_decision_loading.is_none());
            view.refresh_inline_projects(&[project], cx);
            view.refresh_inline_projects(&[project], cx);
            assert!(view.inline_refresh_pending);
        });
    });
    window
        .condition(&view, |view, _| {
            !view.inline_refresh_pending
                && view.direct_decision_loading.is_none()
                && view
                    .state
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
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| assert!(view.read(cx).state.pending_answer.is_none()));
    let history = executor
        .block_on(data.load_decision_history(vec![project], project, decision, None))
        .unwrap();
    assert_eq!(
        history
            .events
            .iter()
            .filter(|event| matches!(event.event, DomainEvent::DecisionAnswered { .. }))
            .count(),
        1
    );
}
