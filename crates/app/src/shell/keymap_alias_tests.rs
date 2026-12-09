use super::*;
use crate::keymap::{ActionId, KeymapState};

#[gpui::test]
async fn persisted_alias_conflict_uses_the_displayed_winner_in_the_shell(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let new_work = if cfg!(windows) { "ctrl-n" } else { "cmd-n" };
    let inbox = if cfg!(windows) { "ctrl-i" } else { "cmd-i" };
    std::fs::write(
        root.path().join("keymap.json"),
        serde_json::json!({"open_settings": new_work, "find_in_chat": "invalid--key"}).to_string(),
    )
    .unwrap();
    let shell_path = super::startup_tests::controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::startup_tests::scratch_launch(root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(move |window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| {
        let keymap = cx.global::<KeymapState>();
        assert!(
            keymap
                .conflicts()
                .contains(&(ActionId::OpenSettings, ActionId::NewWork))
        );
        assert_eq!(keymap.chord(ActionId::FindInChat), Some("invalid--key"));
        shell.read(cx).focus_handle.clone().focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes(new_work);
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Settings,
        "the first parsed-equivalent binding must win"
    );
    window.update(|window, cx| {
        cx.global_mut::<KeymapState>()
            .set(ActionId::OpenSettings, None)
            .unwrap();
        shell.read(cx).focus_handle.clone().focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes(new_work);
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::HullConversation,
        "unbinding Settings restores the default lead-chat shortcut"
    );
    window.update(|window, cx| {
        shell.read(cx).focus_handle.clone().focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes(inbox);
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Inbox,
        "non-conflicting shortcuts remain usable"
    );
}
