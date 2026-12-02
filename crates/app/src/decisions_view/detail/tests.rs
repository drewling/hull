use super::*;
use crate::keymap::{ActionId, KeymapState};
use gpui::{Focusable as _, KeyDownEvent, Keystroke, ModifiersChangedEvent};

#[gpui::test]
fn tab_wrap_reveals_the_inbox_requester_after_the_answer_field(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| cx.set_global(KeymapState::with_path(root.path().join("keymap.json"))));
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(442.)));
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            let option = snapshot.request.response_options[0].clone();
            snapshot
                .request
                .response_options
                .extend([option.clone(), option]);
            let decision = snapshot.request.id;
            let project = snapshot.request.scope.project().unwrap();
            let requester = snapshot.request.origin.requester;
            view.state
                .seat_names
                .insert((project, requester), ("Reviewer".into(), None));
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(decision, true, window, cx);
        });
        window.draw(cx).clear(cx);
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let answer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Your answer"))
            .expect("answer field");
        assert_eq!(answer.focused(), Some(true));
        assert!(
            answer.visible() && answer.bounds().bottom() <= gpui::px(442.),
            "focused answer clipped: {:?}",
            answer.bounds()
        );
        let requester = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open Reviewer"))
            .expect("requester link");
        let viewport = view.read(cx).detail_scroll.bounds();
        assert!(
            requester.bounds().bottom() <= viewport.top(),
            "the requester must require a reveal after answer focus: {:?}, {viewport:?}",
            requester.bounds()
        );
    });
    let mut reached = false;
    for _ in 0..30 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            if let Some(item) = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Open Reviewer") && item.focused() == Some(true))
            {
                let viewport = view.read(cx).detail_scroll.bounds();
                assert!(
                    item.visible()
                        && item.bounds().top() >= viewport.top()
                        && item.bounds().bottom() <= viewport.bottom(),
                    "focused requester clipped: {:?}, {viewport:?}",
                    item.bounds()
                );
                reached = true;
            }
        });
        if reached {
            break;
        }
    }
    assert!(reached, "Tab reaches requesting seat after answer");
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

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
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            prepare_recording_draft(view, decision, window, cx)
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
    assert_draft_unsent(&view, window);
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
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.inline = true;
            let microphone = prepare_recording_draft(view, decision, window, cx);
            view.set_inline_visibility(true, cx);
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
    assert_draft_unsent(&view, window);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

fn prepare_recording_draft(
    view: &mut DecisionsView,
    decision: DecisionId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<DecisionsView>,
) -> crate::dictation::tests::FakeMicrophone {
    let (dictation, microphone) =
        crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
    view.dictation = dictation;
    view.select(decision, true, window, cx);
    view.editor.update(cx, |editor, cx| {
        editor.set_value("Keep this draft", window, cx)
    });
    microphone
}

fn assert_draft_unsent(view: &gpui::Entity<DecisionsView>, window: &mut gpui::VisualTestContext) {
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
async fn inline_history_error_during_press_preserves_record_target(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        let mut preferences = crate::voice_preferences::VoicePreferences::load(Some(root.path()));
        preferences.hold_to_talk = false;
        cx.set_global(preferences);
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let initial = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &initial,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.run_until_parked();
    let reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    let microphone = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.inline = true;
            let microphone = prepare_recording_draft(view, decision, window, cx);
            view.set_inline_visibility(true, cx);
            microphone
        })
    });
    let target = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dictate"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_mouse_down(target, gpui::MouseButton::Left, gpui::Modifiers::default());
    drop(reads);
    window
        .condition(&view, |view, _| view.detail_read_error.is_some())
        .await;
    window.simulate_mouse_up(target, gpui::MouseButton::Left, gpui::Modifiers::default());
    window.run_until_parked();
    assert!(
        *microphone.capturing.borrow(),
        "the same press starts recording after history error"
    );
    assert_draft_unsent(&view, window);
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
