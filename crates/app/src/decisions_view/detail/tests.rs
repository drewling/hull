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
fn full_inbox_releases_dictation_on_modifier_change(cx: &mut gpui::TestAppContext) {
    modifier_release_stops_inbox_dictation(cx, false);
}

#[gpui::test]
fn inline_inbox_releases_dictation_on_modifier_change(cx: &mut gpui::TestAppContext) {
    modifier_release_stops_inbox_dictation(cx, true);
}
