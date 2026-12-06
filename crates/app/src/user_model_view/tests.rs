use super::*;
use gpui::{IntoElement, Render, div};

#[gpui::test]
async fn retrying_a_stale_learned_profile_reads_newer_changes_without_replay(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::ToastWindowExt as _;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let clock = test_cx.executor();
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| UserModelView::new(data.host_data(), window.window_handle(), cx));
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window
        .condition(&view, |view, _| view.profile.is_some())
        .await;
    let revision = executor.block_on(runtime.user_profile()).unwrap().revision;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.notice = Some("Learning paused.".into());
            view.reload_error = Some("Couldn’t refresh profile.".into());
            view.show_failure(window, cx);
        });
        assert!(
            window.toasts(cx).is_empty(),
            "background failure stays scoped"
        );
        view.update(cx, |view, cx| view.set_active(true, cx));
    });
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(window.toasts(cx).len(), 1);
        window.draw(cx).clear(cx);
    });
    let stale_retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry refresh"))
            .unwrap()
            .bounds()
            .center()
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.set_active(false, cx)));
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.update(|_, cx| {
        assert!(!view.read(cx).loading, "off-page Retry cannot start a read");
        view.update(cx, |view, cx| view.set_active(true, cx));
    });
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.update(|_, cx| {
        assert!(
            !view.read(cx).loading,
            "dismissed retry cannot start a read"
        )
    });
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.dismissed);
            view.set_active(false, cx);
            view.set_active(true, cx);
        });
        assert!(
            window.toasts(cx).is_empty(),
            "explicit dismissal survives navigation"
        );
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some("Retry loading profile"))
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some("Couldn’t refresh profile."))
        );
    });
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry loading profile"))
            .unwrap()
            .bounds()
            .center()
    });
    executor
        .block_on(runtime.set_profile_learning(revision, false))
        .unwrap();
    let newer = executor.block_on(runtime.user_profile()).unwrap();
    assert_ne!(newer.revision, revision);
    window.update(|_, cx| {
        let profile = view.read(cx).profile.as_ref().unwrap();
        assert_eq!(
            profile.revision, revision,
            "keep the last loaded snapshot until Retry"
        );
        assert!(profile.learning_enabled);
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            !view.loading && view.reload_error.is_none()
        })
        .await;
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.notice.is_none());
        let profile = view.profile.as_ref().unwrap();
        assert_eq!(profile.revision, newer.revision);
        assert!(!profile.learning_enabled, "Retry must show the saved pause");
        assert!(window.toasts(cx).is_empty());
    });
    assert_eq!(
        executor.block_on(runtime.user_profile()).unwrap().revision,
        newer.revision,
        "Retry must not replay a change"
    );
}

#[gpui::test]
async fn a_real_read_failure_after_update_now_keeps_the_profile_and_offers_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let answer = crate::runtime_data::test_support::ask_routed_question(&data);
    executor.block_on(runtime.answer_decision(answer)).unwrap();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| UserModelView::new(data.host_data(), window.window_handle(), cx));
        view.update(cx, |view, cx| view.set_active(true, cx));
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window
        .condition(&view, |view, _| view.profile.is_some())
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let before = executor.block_on(runtime.user_profile()).unwrap();
    // A stopped runtime refuses both the change and the read after it, as a real failure would.
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    let update = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Update now"))
            .map(|item| item.bounds().center())
    });
    window.simulate_click(
        update.expect("Update now is offered"),
        gpui::Modifiers::default(),
    );
    window
        .condition(&view, |view, _| view.reload_error.is_some())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view.profile.is_some(), "the last loaded profile stays");
        assert!(view.notice.is_some(), "the change's own failure is kept");
        let labels: Vec<_> = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        assert!(
            labels.iter().any(|label| label == "Retry refresh"),
            "{labels:?}"
        );
    });
    let after = executor.block_on(async {
        let reopened = hull_runtime::Runtime::open_local(root.path())
            .await
            .unwrap();
        let profile = reopened.user_profile().await.unwrap();
        reopened
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
        profile
    });
    assert_eq!(
        after.revision, before.revision,
        "the failed change wrote nothing"
    );
}

#[gpui::test]
async fn confirming_reset_removes_the_profile_and_evidence(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let project = data.project();
    for _ in 0..2 {
        let answer = crate::runtime_data::test_support::ask_routed_question(&data);
        executor.block_on(runtime.answer_decision(answer)).unwrap();
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    let provider = std::sync::Arc::new(ScriptedProvider::new(vec![
        text_turn("Previous profile"),
        text_turn("Current profile"),
    ]));
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        provider,
    ));
    for _ in 0..2 {
        executor
            .block_on(runtime.rewrite_user_profile(
                hull_runtime::RouteId::from("host-wake-test"),
                tokio_util::sync::CancellationToken::new(),
            ))
            .unwrap();
    }
    let seeded = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(seeded.text, "Current profile");
    assert_eq!(seeded.previous_text.as_deref(), Some("Previous profile"));
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| UserModelView::new(data.host_data(), window.window_handle(), cx));
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted Learned view");
    window
        .condition(&view, |view, _| {
            view.profile
                .as_ref()
                .is_some_and(|profile| profile.evidence.len() == 2)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = view.read(cx).reset_focus.clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("space");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(view.read(cx).cancel_focus.is_focused(window));
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| assert!(view.read(cx).confirm_focus.is_focused(window)));
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, _| {
            !view.busy
                && view
                    .profile
                    .as_ref()
                    .is_some_and(|profile| profile.evidence.is_empty())
        })
        .await;
    let cleared = executor.block_on(runtime.user_profile()).unwrap();
    assert!(cleared.text.is_empty());
    assert!(cleared.previous_text.is_none());
    assert!(cleared.evidence.is_empty());
    assert_eq!(cleared.new_evidence_count, 0);
    assert!(!cleared.rewrite_required && !cleared.forget_rebuild_required);
    assert!(cleared.learning_enabled);
}

#[gpui::test]
async fn retired_reset_confirmation_cannot_submit_a_replacement(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui_component::WindowExt as _;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| UserModelView::new(data.host_data(), window.window_handle(), cx));
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted Learned view");
    window
        .condition(&view, |view, _| view.profile.is_some())
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.begin_confirmation(window, cx);
            let old = view.confirmation.clone().unwrap();
            view.cancel_confirmation(window, cx);
            window.close_dialog(cx);
            view.begin_confirmation(window, cx);
            let current = view.confirmation.clone().unwrap();
            assert_eq!(*old, *current);
            assert!(!view.confirm(&old, cx));
            assert!(
                view.confirmation
                    .as_ref()
                    .is_some_and(|live| Rc::ptr_eq(live, &current))
            );
            assert!(!view.busy);
        });
    });
}

#[gpui::test]
async fn tab_reveals_learned_evidence_and_reset_in_a_short_window(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    };
    struct Host {
        view: gpui::Entity<UserModelView>,
        scroll: gpui::ScrollHandle,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("learned-test-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(self.view.clone())
        }
    }
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    for _ in 0..4 {
        let answer = crate::runtime_data::test_support::ask_routed_question(&data);
        executor.block_on(runtime.answer_decision(answer)).unwrap();
    }
    let evidence = executor.block_on(runtime.user_profile()).unwrap().evidence;
    let first = evidence.first().unwrap().id;
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let scroll = gpui::ScrollHandle::new();
        let view = cx.new(|cx| {
            let mut view = UserModelView::new(data.host_data(), window.window_handle(), cx);
            view.scroll = scroll.clone();
            view
        });
        *capture.borrow_mut() = Some((view.clone(), scroll.clone()));
        Host { view, scroll }
    });
    let (view, scroll) = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window
        .condition(&view, |view, _| {
            view.profile.as_ref().is_some_and(|p| p.evidence.len() == 4)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = view.read(cx).evidence_focus.get(&first).unwrap().clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    let mut saw_next = false;
    let mut found_reset = false;
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        let result = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let view = view.read(cx);
            saw_next |= view
                .evidence_focus
                .iter()
                .any(|(id, focus)| *id != first && focus.is_focused(window));
            if !view.reset_focus.is_focused(window) {
                return None;
            }
            let bounds = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Reset profile"))
                .unwrap()
                .bounds();
            Some((scroll.bounds(), bounds))
        });
        if let Some((viewport, bounds)) = result {
            assert!(saw_next, "Tab reaches another evidence action first");
            assert!(
                bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
                "focused Reset {bounds:?} outside {viewport:?}"
            );
            found_reset = true;
            break;
        }
    }
    assert!(saw_next, "Tab reaches another evidence action");
    assert!(found_reset, "Tab reaches Reset profile");
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn keyboard_forget_removes_only_the_selected_evidence(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    for _ in 0..2 {
        let answer = crate::runtime_data::test_support::ask_routed_question(&data);
        executor.block_on(runtime.answer_decision(answer)).unwrap();
    }
    let evidence = executor.block_on(runtime.user_profile()).unwrap().evidence;
    let first = evidence.first().unwrap().id;
    let second = evidence.get(1).unwrap().id;
    let (view, window) = test_cx.add_window_view(|window, cx| {
        UserModelView::new(data.host_data(), window.window_handle(), cx)
    });
    window
        .condition(&view, |view, _| {
            view.profile.as_ref().is_some_and(|p| p.evidence.len() == 2)
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = view.read(cx).evidence_focus.get(&first).unwrap().clone();
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .evidence_focus
                .get(&second)
                .unwrap()
                .is_focused(window)
        );
    });
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .evidence_focus
                .get(&first)
                .unwrap()
                .is_focused(window)
        );
    });
    for chord in [
        "cmd-enter",
        "ctrl-enter",
        "alt-enter",
        "shift-enter",
        "cmd-space",
        "ctrl-space",
        "alt-space",
        "shift-space",
    ] {
        window.simulate_keystrokes(chord);
        window.update(|_, cx| assert!(view.read(cx).confirmation.is_none()));
    }
    window.simulate_keystrokes("space");
    window
        .condition(&view, |view, _| {
            !view.busy && view.profile.as_ref().is_some_and(|p| p.evidence.len() == 1)
        })
        .await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .evidence_focus
                .get(&second)
                .unwrap()
                .is_focused(window)
        );
    });
    let remaining = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(remaining.evidence.len(), 1);
    assert_eq!(remaining.evidence.first().unwrap().id, second);
}
