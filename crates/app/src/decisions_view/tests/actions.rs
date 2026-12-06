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
