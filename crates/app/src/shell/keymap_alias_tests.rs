use super::*;
use crate::keymap::{ActionId, KeymapState};

#[gpui::test]
fn persisted_alias_conflict_uses_the_displayed_winner_in_the_shell(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("keymap.json"),
        r#"{"open_settings":"cmd-n","find_in_chat":"invalid--key"}"#,
    )
    .unwrap();
    let launch = crate::launch::AppLaunch {
        data_dir: Some(root.path().to_owned()),
        shell_path: None,
        inherited_shell_environment: Vec::new(),
        fixture: Some(crate::view_model::fixture_snapshot(
            crate::view_model::CaptureState::Populated,
        )),
    };
    let (shell, window) = cx.add_window_view(move |window, cx| AppShell::new(window, cx, launch));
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
    window.simulate_keystrokes("cmd-n");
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
    window.simulate_keystrokes("cmd-n");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::HullConversation,
        "unbinding Settings restores the default lead-chat shortcut"
    );
    window.update(|window, cx| {
        shell.read(cx).focus_handle.clone().focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("cmd-i");
    assert_eq!(
        window.update(|_, cx| shell.read(cx).destination),
        AppDestination::Inbox,
        "non-conflicting shortcuts remain usable"
    );
}
