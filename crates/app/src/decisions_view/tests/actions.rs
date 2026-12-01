use super::*;
use hull_runtime::DecisionInboxFilter;

async fn mount_waiting_inbox(
    test_cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeProjectData,
) -> (
    gpui::Entity<DecisionsView>,
    &mut gpui::VisualTestContext,
    hull_core::DecisionId,
    hull_core::DecisionId,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(600.)));
    window
        .condition(&view, |view, _| view.state.rows.len() == 2)
        .await;
    let (first, second) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let ids = view
                .state
                .rows
                .iter()
                .map(|row| row.request.id)
                .collect::<Vec<_>>();
            assert_eq!(ids.len(), 2);
            let (first, second) = (ids[0], ids[1]);
            view.select(first, false, window, cx);
            view.row_focus_handle.focus(window, cx);
            (first, second)
        })
    });
    (view, window, first, second)
}

#[gpui::test]
async fn inbox_navigation_actions_move_between_rows(test_cx: &mut gpui::TestAppContext) {
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    crate::runtime_data::test_support::ask_routed_question(&data);
    crate::runtime_data::test_support::ask_routed_question(&data);
    let (view, window, first, second) = mount_waiting_inbox(test_cx, data.clone()).await;

    window.dispatch_action(crate::decisions_view::MoveNextInboxItem);
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(second)
    );
    window.dispatch_action(crate::decisions_view::MovePreviousInboxItem);
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(first)
    );
}

#[gpui::test]
async fn enter_activates_the_selected_item_and_escape_restores_row_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    crate::runtime_data::test_support::ask_routed_question(&data);
    crate::runtime_data::test_support::ask_routed_question(&data);
    let (view, window, _, second) = mount_waiting_inbox(test_cx, data.clone()).await;

    window.dispatch_action(crate::decisions_view::MoveNextInboxItem);
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let state = view.read(cx);
        assert_eq!(state.state.selected, Some(second));
        assert!(state.detail_open, "activation opens the selected detail");
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let state = view.read(cx);
        assert!(!state.detail_open, "Escape action closes the detail");
        assert!(
            state.row_focus_handle.is_focused(window),
            "closing the detail returns focus to the selected row"
        );
    });
}

#[gpui::test]
async fn compact_back_focuses_a_visible_control_when_refresh_removes_the_last_row(
    test_cx: &mut gpui::TestAppContext,
) {
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    crate::runtime_data::test_support::ask_routed_question(&data);
    crate::runtime_data::test_support::ask_routed_question(&data);
    let (view, window, first, _) = mount_waiting_inbox(test_cx, data).await;
    window.simulate_keystrokes("enter");
    let saved_row = window.update(|_, cx| {
        view.read(cx)
            .state
            .rows
            .iter()
            .find(|row| row.request.id == first)
            .unwrap()
            .clone()
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.draft = "keep this answer".into();
            view.state.rows.clear();
            assert!(view.state.select(None));
            view.detail_focus_handle.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(!view.detail_open);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items.iter().any(|item| item.visible()
                && item.focused() == Some(true)
                && item.role() == Some(gpui::Role::Button)),
            "fallback focus must be a visible button"
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.state.rows.push(saved_row);
            assert!(view.state.select(Some(first)));
            assert_eq!(view.state.draft, "keep this answer");
        })
    });
}

#[gpui::test]
async fn compact_back_keeps_inbox_focus_when_filters_are_disabled(
    test_cx: &mut gpui::TestAppContext,
) {
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    crate::runtime_data::test_support::ask_routed_question(&data);
    crate::runtime_data::test_support::ask_routed_question(&data);
    let (view, window, _, _) = mount_waiting_inbox(test_cx, data).await;
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.rows.clear();
            assert!(view.state.select(None));
            view.state.answer_in_flight = true;
            view.detail_focus_handle.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert!(
            view.focus_handle.is_focused(window),
            "disabled filters must not move focus outside Inbox"
        );
    });
}

async fn mount_inline_answer(
    test_cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeProjectData,
    project: hull_core::ProjectId,
    seat: hull_core::SeatId,
    decision: hull_core::DecisionId,
) -> (gpui::Entity<DecisionsView>, &mut gpui::VisualTestContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = DecisionsView::new_inline(
            data.host_data(),
            (
                Some(project),
                seat,
                hull_core::RunId::new(),
                hull_core::MessageId::new(),
                hull_core::ToolCallId::from_uuid(decision.as_uuid()),
            ),
            decision,
            window,
            cx,
        );
        view.inline_source = None;
        view
    });
    window
        .condition(&view, |view, _| view.state.can_answer())
        .await;
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    (view, window)
}

#[gpui::test]
async fn focus_choices_action_moves_focus_from_the_inline_editor(
    test_cx: &mut gpui::TestAppContext,
) {
    let (_root, _runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let input = crate::runtime_data::test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let project = data.project();
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let (view, window) = mount_inline_answer(test_cx, data.clone(), project, seat, decision).await;

    window.dispatch_action(crate::decisions_view::FocusInboxChoices);
    window.update(|window, cx| {
        assert!(
            view.read(cx).choice_focus_handle.is_focused(window),
            "the choice action moves focus away from the editor"
        );
    });
}

#[gpui::test]
async fn escape_from_the_inline_editor_restores_choice_focus(test_cx: &mut gpui::TestAppContext) {
    let (_root, _runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let input = crate::runtime_data::test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let project = data.project();
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let (view, window) = mount_inline_answer(test_cx, data.clone(), project, seat, decision).await;

    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(
            view.read(cx).choice_focus_handle.is_focused(window),
            "Escape dispatches the focus action from the inline editor"
        );
    });
}
