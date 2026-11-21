use super::*;
use hull_runtime::DecisionInboxFilter;

#[gpui::test]
async fn inbox_actions_move_activate_and_restore_row_focus(test_cx: &mut gpui::TestAppContext) {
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
    let (_root, store, _runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    crate::runtime_data::test_support::create_routed_question(&data, &store);
    crate::runtime_data::test_support::create_routed_question(&data, &store);
    let view_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&view_data, DecisionInboxFilter::WaitingOnYou, window, cx)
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
            view.select(ids[0], false, window, cx);
            view.row_focus_handle.focus(window, cx);
            (ids[0], ids[1])
        })
    });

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
async fn inline_choices_action_restores_focus_from_the_answer_editor(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, store, _runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let input = crate::runtime_data::test_support::create_routed_question(&data, &store);
    let decision = input.answer.decision;
    let project = data.project();
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, decision))
        .unwrap()
        .unwrap()
        .snapshot;
    let seat = snapshot.request.origin.requester;
    let view_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = DecisionsView::new_inline(
            view_data.host_data(),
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

    window.dispatch_action(crate::decisions_view::FocusInboxChoices);
    window.update(|window, cx| {
        assert!(
            view.read(cx).choice_focus_handle.is_focused(window),
            "the choice action moves focus away from the editor"
        );
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(
            view.read(cx).choice_focus_handle.is_focused(window),
            "Escape dispatches the focus action from the inline editor"
        );
    });
}
