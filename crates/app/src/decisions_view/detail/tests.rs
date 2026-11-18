use super::*;
use crate::keymap::{ActionId, KeymapState};
use gpui::{Focusable as _, KeyDownEvent, Keystroke, ModifiersChangedEvent};

fn modifier_release_stops_inbox_dictation(test_cx: &mut gpui::TestAppContext, inline: bool) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut keymap = KeymapState::with_path(root.path().join("keymap.json"));
    keymap
        .set(ActionId::Dictate, Some("ctrl-k".into()))
        .unwrap();
    test_cx.update(|cx| cx.set_global(keymap));
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let clock = test_cx.executor();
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
    let microphone = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.inline = inline;
            view.detail_visible = true;
            view.select(decision, true, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
            microphone
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("ctrl-k").unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    assert!(
        *microphone.capturing.borrow(),
        "fake microphone should start"
    );
    window.simulate_event(ModifiersChangedEvent::default());
    window.run_until_parked();
    assert!(
        !*microphone.capturing.borrow(),
        "releasing Control must stop the Inbox hold"
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
fn leaving_narrow_inbox_detail_stops_recording_without_losing_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    window.run_until_parked();
    let microphone = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(decision, true, window, cx);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep this draft", window, cx)
            });
            microphone
        })
    });
    start_inbox_recording(window);
    assert!(*microphone.capturing.borrow(), "recording started");
    let back = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹ Questions"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(back, gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert!(!view.read(cx).detail_open, "Back closed detail"));
    assert!(
        !*microphone.capturing.borrow(),
        "leaving detail must release the microphone"
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this draft");
        assert!(view.submitted_decisions.is_empty());
        assert!(view.answer_task.is_none());
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
fn hiding_inline_question_stops_recording_without_losing_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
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
    window.run_until_parked();
    let microphone = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.inline = true;
            view.select(decision, true, window, cx);
            view.set_inline_visibility(true, cx);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep this draft", window, cx)
            });
            microphone
        })
    });
    start_inbox_recording(window);
    assert!(*microphone.capturing.borrow(), "recording started");
    window.update(|_, cx| view.update(cx, |view, cx| view.set_inline_visibility(false, cx)));
    window.run_until_parked();
    assert!(
        !*microphone.capturing.borrow(),
        "hiding a question must release the microphone"
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this draft");
        assert!(view.submitted_decisions.is_empty());
        assert!(view.answer_task.is_none());
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn start_inbox_recording(window: &mut gpui::VisualTestContext) {
    let record = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dictate"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(record, gpui::Modifiers::default());
    window.run_until_parked();
}

#[gpui::test]
async fn history_loading_during_mic_press_keeps_the_target(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, _runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    crate::runtime_data::test_support::create_routed_question(&data, &store);
    crate::runtime_data::test_support::create_routed_question(&data, &store);
    let initial = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &initial,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    window
        .condition(&view, |view, _| {
            view.state.rows.len() == 2 && !view.history.is_empty()
        })
        .await;
    let reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let (microphone, selected) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let first = view.state.selected.unwrap();
            let next = view
                .state
                .rows
                .iter()
                .map(|row| row.request.id)
                .find(|id| *id != first)
                .unwrap();
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            view.select(next, true, window, cx);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep this draft", window, cx)
            });
            assert!(view.history.is_empty());
            (microphone, next)
        })
    });
    let position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dictate"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_mouse_down(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    drop(reads);
    window
        .condition(&view, |view, _| {
            view.history_for == Some(selected) && !view.history.is_empty()
        })
        .await;
    window.simulate_mouse_up(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window.run_until_parked();
    assert!(
        *microphone.capturing.borrow(),
        "the same click starts recording after history loads"
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this draft");
        assert_eq!(
            view.state.selected().unwrap().request.state,
            hull_core::DecisionState::Open
        );
        assert!(view.submitted_decisions.is_empty());
        assert!(view.answer_task.is_none());
    });
}

#[gpui::test]
fn full_inbox_releases_dictation_on_modifier_change(cx: &mut gpui::TestAppContext) {
    modifier_release_stops_inbox_dictation(cx, false);
}

#[gpui::test]
fn inline_inbox_releases_dictation_on_modifier_change(cx: &mut gpui::TestAppContext) {
    modifier_release_stops_inbox_dictation(cx, true);
}
