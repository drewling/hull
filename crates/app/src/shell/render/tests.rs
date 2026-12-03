use gpui::{Modifiers, px, size};
use gpui_component::WindowExt as _;

#[gpui::test]
#[expect(
    clippy::disallowed_methods,
    reason = "GPUI animation uses wall-clock time"
)]
async fn startup_details_dialog_dismiss_keeps_contextual_retry(cx: &mut gpui::TestAppContext) {
    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = super::super::startup_tests::controlled_shell(
        root.path(),
        "printf private-shell-output >&2; exit 7",
    );
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = super::super::startup_tests::scratch_launch(root.path(), &shell_path);
    let (shell, window) = super::super::startup_tests::mount_shell_with_toasts(cx, launch);
    window.simulate_resize(size(px(760.), px(800.)));
    window
        .condition(&shell, |shell, _| {
            shell.runtime_startup_error.is_some() && shell.runtime_bootstrap_task.is_none()
        })
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Details")),
    )
    .await;
    assert!(snapshots.iter().any(|item| item.label() == Some("Details")));
    let focused = (0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Details") && item.focused() == Some(true))
        })
    });
    assert!(focused, "Details is keyboard reachable");
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(window.has_active_dialog(cx));
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Startup details"))
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Dismiss notice"))
        );
        assert!(!items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("private-shell-output"))
        }));
    });
    window.simulate_keystrokes("escape");
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| { item.label() == Some("Details") && item.focused() == Some(true) }),
            "Escape returns focus to Details"
        );
    });
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    std::thread::sleep(std::time::Duration::from_millis(400));
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dismiss notice"))
            .unwrap()
            .bounds()
    });
    window.simulate_mouse_move(dismiss.center(), None, Modifiers::default());
    window.simulate_click(dismiss.center(), Modifiers::default());
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!window.has_active_dialog(cx));
        assert!(shell.read(cx).runtime_startup_error.is_some());
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry starting Hull")),
            "dismiss keeps contextual Retry"
        );
    });
}
