use crate::keymap::{ActionId, KeymapState};
use crate::settings_view::{SettingsPage, SettingsView};

#[gpui::test]
fn shortcut_retry_does_not_overwrite_preexisting_external_change(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, os::unix::fs::PermissionsExt, rc::Rc};
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("keymap");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("keymap.json");
    let external = br#"{"open_settings":"ctrl-alt-x"}"#;
    std::fs::write(&path, external).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(path.clone()));
        // Holding the Quick Entry shortcut would register the test process as an app (#7867).
        let mut preferences =
            crate::voice_preferences::VoicePreferences::load(Some(root.path()));
        preferences.quick_entry_shortcut = false;
        cx.set_global(preferences);
    });
    let slot = Rc::new(RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        *mounted.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
    });
    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("ctrl-alt-z");
    let dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry shortcut save"))
            .unwrap()
            .bounds()
    });
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert!(settings.read(cx).shortcut_save_failure.is_none());
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            Some("secondary-k")
        );
    });
    assert_eq!(std::fs::read(&path).unwrap(), external);
}
