use super::*;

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
