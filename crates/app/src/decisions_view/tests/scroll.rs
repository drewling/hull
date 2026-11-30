use super::*;

#[gpui::test]
fn tab_wrap_reveals_the_answered_requester(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let mounted = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = mounted.clone();
    let (_root_view, window) = test_cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::Answered, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = mounted.borrow().clone().expect("mounted Inbox");
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut row, _) = crate::decisions::test_support::fixture();
            row.request.state = hull_core::DecisionState::Answered;
            row.request.blocked.summary = "The answer is already recorded.\n".repeat(40);
            let requester = row.request.origin.requester;
            let project = row.request.scope.project().expect("project question");
            view.state
                .seat_names
                .insert((project, requester), ("Reviewer".into(), None));
            view.state.selected = Some(row.request.id);
            view.state.rows = vec![row];
            view.state.status = InboxStatus::Ready;
            view.detail_open = true;
            view.focus_handle.focus(window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let scroll = &view.read(cx).detail_scroll;
        let button = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open Reviewer"))
            .expect("answered requester action is mounted");
        assert!(
            button.bounds().top() >= scroll.bounds().bottom(),
            "requester must start clipped"
        );
    });
    let reached = (0..12).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let Some(button) = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Open Reviewer") && item.focused() == Some(true))
            else {
                return false;
            };
            let viewport = view.read(cx).detail_scroll.bounds();
            assert!(
                button.bounds().top() >= viewport.top()
                    && button.bounds().bottom() <= viewport.bottom(),
                "Tab must reveal the focused requester in the detail viewport"
            );
            true
        })
    });
    assert!(reached, "answered requester must be reachable by Tab");
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises Escape priority during voice capture and the actual compact close-detail key route."
)]
async fn compact_back_reveals_the_selected_question(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("scratch data");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("test host");
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx);
        let (dictation, _) =
            crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
        view.dictation = dictation;
        view
    });
    window.simulate_resize(gpui::size(px(800.), px(450.)));
    window.run_until_parked();
    let selected = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.state.status = InboxStatus::Ready;
            view.state.rows = (0..20)
                .map(|_| crate::decisions::test_support::fixture().0)
                .collect();
            let selected = view.state.rows.last().expect("question").request.id;
            view.select(selected, true, window, cx);
            selected
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            assert!(view.detail_open);
            view.dictation
                .update(cx, |dictation, cx| dictation.begin(cx));
        });
    });
    window.run_until_parked();
    assert!(window.update(|_, cx| view.read(cx).dictation.read(cx).is_active(cx)));
    window.simulate_keystrokes("escape");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("escape").expect("Escape parses"),
    });
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.detail_open,
            "voice capture owns Escape before close-detail"
        );
        assert!(!view.dictation.read(cx).is_active(cx));
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert!(view.row_focus_handle.is_focused(window));
        assert_eq!(view.state.selected, Some(selected));
        assert!(
            view.list_scroll.offset().y < px(0.),
            "selected row must be scrolled into view"
        );
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
