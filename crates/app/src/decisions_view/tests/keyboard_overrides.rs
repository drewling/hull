use super::*;
use crate::keymap::{ActionId, KeymapState};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises saved Inbox bindings, row navigation, and choice focus together."
)]
async fn inbox_row_respects_remapped_and_unbound_shortcuts(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut keymap = KeymapState::with_path(root.path().join("keymap.json"));
    keymap.set(ActionId::AcceptInbox, None).unwrap();
    keymap.set(ActionId::NextInbox, Some("n".into())).unwrap();
    keymap.set(ActionId::AnswerInbox, Some("j".into())).unwrap();
    test_cx.update(|cx| {
        cx.bind_keys(crate::hull_row::key_bindings());
        cx.set_global(keymap);
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(700.)));
    window.run_until_parked();
    let (first, second) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut first, _) = crate::decisions::test_support::fixture();
            let mut option = first.request.response_options[0].clone();
            option.id = hull_core::DecisionOptionId::new();
            option.label = "Alternative".into();
            first.request.response_options.push(option);
            let (mut second, _) = crate::decisions::test_support::fixture();
            second.request.scope = first.request.scope;
            let ids = (first.request.id, second.request.id);
            view.state.rows = vec![first, second];
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.select(Some(ids.0)));
            view.row_focus_handle.focus(window, cx);
            ids
        })
    });
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open, "unbound Enter must not activate the row");
        assert!(!view.state.answer_in_flight);
    });
    window.simulate_keystrokes("j");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.state.selected,
            Some(first),
            "remapped Answer must not move the row"
        );
        assert_eq!(
            view.state.answer_status.as_deref(),
            Some("Choose an answer")
        );
    });
    window.simulate_keystrokes("n");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(second)
    );
    window.simulate_keystrokes("up");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(first),
        "native Up remains available"
    );
    window.update(|_, cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::AnswerInbox, Some("down".into()))
            .unwrap()
    });
    window.simulate_keystrokes("down");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(first),
        "a named Down binding must win over the arrow fallback"
    );
    window.update(|_, cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::AnswerInbox, None)
            .unwrap()
    });
    window.simulate_keystrokes("down");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(second),
        "unassigned Down retains native row navigation"
    );
    window.simulate_keystrokes("up");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(first)
    );
    window.update(|_, cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::NextInbox, None)
            .unwrap()
    });
    window.simulate_keystrokes("j");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(first),
        "unbound j must not navigate the rows"
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.choice_focus_handle.focus(window, cx))
    });
    window.simulate_keystrokes("j");
    assert_eq!(
        window.update(|_, cx| view.read(cx).choice_focus),
        Some((first, 1)),
        "j remains local to answer choices"
    );
    drop(view);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
