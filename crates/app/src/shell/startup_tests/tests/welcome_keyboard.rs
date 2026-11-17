use super::*;
use hull_core::{CommandId, ProjectId};
use std::time::Duration;

#[gpui::test]
async fn welcome_example_enter_fills_draft_after_real_tab(cx: &mut gpui::TestAppContext) {
    welcome_example_keyboard_activation(cx, "enter").await;
}

#[gpui::test]
async fn welcome_example_space_fills_draft_after_real_tab(cx: &mut gpui::TestAppContext) {
    welcome_example_keyboard_activation(cx, "space").await;
}

#[expect(
    clippy::too_many_lines,
    reason = "The mounted journey verifies focus traversal, activation, draft and no send together."
)]
async fn welcome_example_keyboard_activation(cx: &mut gpui::TestAppContext, key: &str) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    assert!(!root.path().join("provider-auth.json").exists());
    hull_runtime::initialize_host_provider_routes(root.path()).unwrap();
    assert!(!root.path().join("provider-auth.json").exists());
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let (host, chat) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.host_runtime_data().unwrap(),
            shell.hull_conversation.clone().unwrap(),
        )
    });
    assert!(
        matches!(
            host.provider_recovery_status(),
            hull_runtime::ProviderRecoveryStatus::CredentialsMissing { .. }
        ),
        "fixture must be configured but disconnected"
    );
    let project = ProjectId::new();
    host.submit_project_command(move |runtime| async move {
        runtime
            .create_project(CommandId::new(), project, "Scratch project".into(), folder)
            .await
    })
    .await
    .unwrap();
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Review priorities: What needs my attention?"))
                // The headline and the examples label are announced, not just drawn.
                && items.iter().any(|item| {
                    item.label() == Some("What do you want to achieve today?")
                        && item.role() == Some(gpui::Role::Heading)
                })
                && items.iter().any(|item| item.label() == Some("Try asking"))
                && items.iter().any(|item| item.label() == Some("Connect"))
                && items.iter().any(|item| {
                    item.label()
                        .is_some_and(|label| label.starts_with("Model: openai-siwc"))
                })
        },
    )
    .await;
    let editor_focus = window.update(|window, cx| {
        chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
        window.draw(cx).clear(cx);
        assert!(chat.read(cx).composer_contains_focus(window, cx));
        window.focused(cx).unwrap()
    });
    window.simulate_keystrokes("tab");
    let after_tab = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            chat.read(cx).composer_contains_focus(window, cx),
            "first Tab should stay within composer controls"
        );
        window.focused(cx).unwrap()
    });
    assert_ne!(
        after_tab, editor_focus,
        "first Tab must move from the composer input"
    );
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        assert_eq!(
            window.focused(cx),
            Some(editor_focus.clone()),
            "Shift-Tab should return to the known editor focus"
        )
    });
    let mut reached = false;
    let mut previous = Some(editor_focus);
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        reached = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focused = window.focused(cx);
            assert_ne!(focused, previous, "Tab must advance to a different control");
            assert!(
                shell.read(cx).focus_handle.contains_focused(window, cx),
                "Tab must stay in the live shell focus tree"
            );
            previous = focused;
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Review priorities: What needs my attention?")
                        && item.focused() == Some(true)
                })
        });
        if reached {
            break;
        }
    }
    assert!(
        host.seat_run_state(crate::seat_view::SeatViewTarget {
            project: None,
            seat: host.hull_seat_id()
        })
        .await
        .unwrap()
        .is_none(),
        "Tab traversal must not send"
    );
    assert!(
        reached,
        "real Tab traversal must reach the example from the composer"
    );
    window.simulate_keystrokes(key);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(chat.read(cx).composer_contains_focus(window, cx));
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.value() == Some("What needs my attention?")),
            "activation fills the draft"
        );
    });
    assert!(
        host.seat_run_state(crate::seat_view::SeatViewTarget {
            project: None,
            seat: host.hull_seat_id()
        })
        .await
        .unwrap()
        .is_none(),
        "example activation must not send"
    );
}
