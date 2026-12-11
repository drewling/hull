use crate::keymap::{ActionId, KeymapState};
use crate::settings_view::{SettingsPage, SettingsView};

#[gpui::test]
fn shortcut_save_failure_keeps_binding_and_retries_after_dismiss(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc};
    let root = tempfile::tempdir().unwrap();
    let blocker = root.path().join("not-a-directory");
    std::fs::write(&blocker, "scratch").unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(blocker.join("keymap.json")));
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
        assert!(settings.read(cx).notice.is_none());
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            Some("secondary-k")
        );
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.label() == Some("Retry")));
        items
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
    std::fs::remove_file(&blocker).unwrap();
    std::fs::create_dir(&blocker).unwrap();
    let changed = br#"{"open_settings":"ctrl-alt-x"}"#;
    std::fs::write(blocker.join("keymap.json"), changed).unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            Some("secondary-k")
        );
        assert!(settings.read(cx).shortcut_save_failure.is_none());
    });
    assert_eq!(std::fs::read(blocker.join("keymap.json")).unwrap(), changed);
    std::fs::remove_file(blocker.join("keymap.json")).unwrap();
    std::fs::remove_dir(&blocker).unwrap();
    std::fs::write(&blocker, "scratch").unwrap();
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
    std::fs::remove_file(&blocker).unwrap();
    std::fs::create_dir(&blocker).unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            Some("ctrl-alt-z")
        );
        assert!(settings.read(cx).shortcut_save_failure.is_none());
    });
}

#[cfg(unix)]
fn block_keymap_replace(path: &std::path::Path) -> impl Drop + use<> {
    use std::os::unix::fs::PermissionsExt;

    struct ReadOnlyDirectory(std::path::PathBuf);

    impl Drop for ReadOnlyDirectory {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    let parent = path.parent().unwrap();
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o500)).unwrap();
    ReadOnlyDirectory(parent.to_owned())
}

#[cfg(windows)]
fn block_keymap_replace(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;

    // Allow the settings view to read existing bytes while refusing replacement.
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE
        .open(path)
        .unwrap()
}

#[gpui::test]
fn shortcut_retry_does_not_overwrite_preexisting_external_change(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc};
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("keymap");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("keymap.json");
    let external = br#"{"open_settings":"ctrl-alt-x"}"#;
    std::fs::write(&path, external).unwrap();
    let blocked = block_keymap_replace(&path);
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(path.clone()));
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
    drop(blocked);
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

#[gpui::test]
async fn conflicting_shortcut_keeps_its_old_chord_and_names_the_actual_action(
    test_cx: &mut gpui::TestAppContext,
) {
    let keymap_dir = tempfile::tempdir().expect("temporary keymap directory");
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(
            keymap_dir.path().join("keymap.json"),
        ));
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(1000.0)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
    });

    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .expect("Command palette shortcut chip is laid out");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let recording = settings.update(cx, |view, _| view.recording);
        assert_eq!(recording, Some(ActionId::OpenCommandPalette));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains("Press Escape to cancel")))
        );
    });

    let sidebar_shortcut = if cfg!(windows) { "ctrl-\\" } else { "cmd-\\" };
    window.simulate_keystrokes(sidebar_shortcut);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let (recording, notice, palette_chord, sidebar_chord) = settings.update(cx, |view, cx| {
            (
                view.recording,
                view.notice.clone(),
                cx.global::<KeymapState>()
                    .chord(ActionId::OpenCommandPalette)
                    .map(str::to_owned),
                cx.global::<KeymapState>()
                    .chord(ActionId::ToggleSidebar)
                    .map(str::to_owned),
            )
        });
        assert_eq!(recording, None);
        assert_eq!(
            notice,
            Some((
                Some(ActionId::OpenCommandPalette),
                "Already used by Toggle sidebar".to_owned(),
            ))
        );
        assert_eq!(palette_chord.as_deref(), Some("secondary-k"));
        assert_eq!(sidebar_chord.as_deref(), Some("secondary-\\"));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains("Already used by Toggle sidebar")))
        );
    });
    let first = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .unwrap();
    let second = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    assert_eq!(second.origin.y - first.origin.y, gpui::px(74.0));
    assert!(
        window.debug_bounds("settings-notice").is_none(),
        "a visible row keeps the refusal message inline"
    );
}

#[gpui::test]
fn tab_stops_shortcut_recording_without_changing_the_binding(test_cx: &mut gpui::TestAppContext) {
    let keymap_dir = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(
            keymap_dir.path().join("keymap.json"),
        ));
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
    });
    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    let before = window.update(|window, cx| {
        assert_eq!(
            settings.read(cx).recording,
            Some(ActionId::OpenCommandPalette)
        );
        window.focused(cx)
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert_eq!(settings.read(cx).recording, None);
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            Some("secondary-k")
        );
        assert_ne!(
            window.focused(cx),
            before,
            "Tab moves focus after recording"
        );
    });
}

#[gpui::test]
async fn escape_keeps_the_chord_and_delete_clears_it(test_cx: &mut gpui::TestAppContext) {
    let keymap_dir = tempfile::tempdir().expect("temporary keymap directory");
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(
            keymap_dir.path().join("keymap.json"),
        ));
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(1000.0)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
    });

    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .expect("Command palette shortcut chip is laid out");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    window.simulate_keystrokes("q");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let chord = cx
            .global::<KeymapState>()
            .chord(ActionId::OpenCommandPalette)
            .map(str::to_owned);
        assert_eq!(chord.as_deref(), Some("secondary-k"));
    });

    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .expect("Command palette shortcut chip remains laid out");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("delete");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            cx.global::<KeymapState>()
                .chord(ActionId::OpenCommandPalette),
            None,
        );
    });
}
#[gpui::test]
fn shortcut_reset_and_restore_retry_the_failed_operation(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc};
    test_cx.update(crate::theme::init_test_app);
    for restore in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("keymap.json");
        let mut keymap = KeymapState::with_path(path.clone());
        keymap
            .set(ActionId::OpenCommandPalette, Some("ctrl-alt-z".to_owned()))
            .unwrap();
        let blocked = block_keymap_replace(&path);
        test_cx.update(|cx| cx.set_global(keymap));
        let slot = Rc::new(RefCell::new(None));
        let mounted = slot.clone();
        let (_, window) = test_cx.add_window_view(move |window, cx| {
            let settings = cx.new(|cx| SettingsView::new(window, cx));
            *mounted.borrow_mut() = Some(settings.clone());
            gpui_kit::base::Root::new(settings, window, cx)
        });
        let settings = slot.borrow().clone().unwrap();
        window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(3000.)));
        window.update(|window, cx| {
            settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
            window.draw(cx).clear(cx);
        });
        let action = if restore {
            window.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .find(|item| item.label() == Some("Restore defaults"))
                    .unwrap()
                    .bounds()
            })
        } else {
            window
                .debug_bounds("shortcut-reset-open_command_palette")
                .unwrap()
        };
        window.simulate_click(action.center(), gpui::Modifiers::default());
        let retry = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(
                cx.global::<KeymapState>()
                    .chord(ActionId::OpenCommandPalette),
                Some("ctrl-alt-z")
            );
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some("Retry"))
                .unwrap()
                .bounds()
        });
        drop(blocked);
        window.simulate_click(retry.center(), gpui::Modifiers::default());
        window.update(|_, cx| {
            assert_eq!(
                cx.global::<KeymapState>()
                    .chord(ActionId::OpenCommandPalette),
                Some("secondary-k")
            );
            assert!(settings.read(cx).shortcut_save_failure.is_none());
        });
    }
}
