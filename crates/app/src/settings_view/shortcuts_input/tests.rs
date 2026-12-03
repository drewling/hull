use crate::keymap::{ActionId, KeymapState};
use crate::settings_view::{SettingsPage, SettingsView};

#[gpui::test]
fn invalid_keymap_notice_can_be_dismissed_and_reopened_without_changing_the_file(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc};

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("keymap.json");
    std::fs::write(&path, "{").unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::load_from_path(path.clone()));
    });
    let slot = Rc::new(RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        *mounted.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(800.)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.select_page(SettingsPage::Shortcuts, cx);
            view.enter(cx);
            view.filter.update(cx, |input, cx| {
                input.set_value("search persists", window, cx);
            });
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    let dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(
            |item| item.label() == Some("Keymap error. Defaults active; reopen after fixing.")
        ));
        let finder = items
            .iter()
            .find(|item| item.label() == Some("Show keymap file in Finder"))
            .unwrap()
            .bounds();
        let reopen = items
            .iter()
            .find(|item| item.label() == Some("Keymap error"))
            .unwrap()
            .bounds();
        assert_eq!(reopen.center().y, finder.center().y);
        assert!(reopen.right() <= finder.left());
        assert!(!items.iter().any(|item| item.label() == Some("Retry")));
        items
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    clock.advance_clock(std::time::Duration::from_millis(300));
    window.run_until_parked();
    let reopen = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| item.label()
            == Some("Keymap error. Defaults active; reopen after fixing.")
            && item.visible()));
        items
            .iter()
            .find(|item| item.label() == Some("Keymap error"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(reopen.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(gpui_kit::base::test_support::snapshots(window).iter().any(
            |item| item.label() == Some("Keymap error. Defaults active; reopen after fixing.")
        ));
        assert!(cx.global::<KeymapState>().file_error_line.is_some());
        assert_eq!(settings.read(cx).filter.read(cx).value(), "search persists");
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{");
}

#[gpui::test]
fn shortcut_group_spacing_stays_compact_while_recording(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc};

    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::default());
    });
    let slot = Rc::new(RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        *mounted.borrow_mut() = Some(settings.clone());
        gpui_kit::base::Root::new(settings, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(800.)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
    });
    let heading = window
        .debug_bounds("shortcut-group-heading-General")
        .unwrap();
    let rows = window.debug_bounds("shortcut-group-rows-General").unwrap();
    assert_eq!(heading.size.height, gpui::px(16.));
    assert_eq!(rows.origin.y - heading.bottom(), gpui::px(8.));

    let chip = window
        .debug_bounds("shortcut-chip-open_command_palette")
        .unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            settings.read(cx).recording,
            Some(ActionId::OpenCommandPalette)
        );
    });
    let recording_rows = window.debug_bounds("shortcut-group-rows-General").unwrap();
    assert_eq!(recording_rows.origin.y, rows.origin.y);
    assert_eq!(recording_rows.size.height - rows.size.height, gpui::px(29.));
}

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

#[gpui::test]
fn shortcut_reset_and_restore_retry_the_failed_operation(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, os::unix::fs::PermissionsExt, rc::Rc};
    test_cx.update(crate::theme::init_test_app);
    for restore in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("keymap.json");
        let mut keymap = KeymapState::with_path(path);
        keymap
            .set(ActionId::OpenCommandPalette, Some("ctrl-alt-z".to_owned()))
            .unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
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
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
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

#[gpui::test]
fn stale_clear_filter_preserves_newer_query_and_page(test_cx: &mut gpui::TestAppContext) {
    use gpui::InputEvent as _;

    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(root.path().join("keymap.json")));
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.select_page(SettingsPage::Shortcuts, cx);
            view.filter.update(cx, |input, cx| {
                input.set_value("no-shortcut-one", window, cx);
            });
        });
        window.draw(cx).clear(cx);
    });
    for change_page in [false, true] {
        window.update(|window, cx| {
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Clear filter"))
                .expect("Clear filter is visible")
                .bounds()
                .center();
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            settings.update(cx, |view, cx| {
                if change_page {
                    view.select_page(SettingsPage::Appearance, cx);
                } else {
                    view.filter.update(cx, |input, cx| {
                        input.set_value("no-shortcut-two", window, cx);
                    });
                }
            });
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            assert_eq!(settings.read(cx).filter.read(cx).value(), "no-shortcut-two");
            if change_page {
                settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
            }
            window.draw(cx).clear(cx);
        });
    }
    let clear = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Clear filter"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(clear.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(settings.read(cx).filter.read(cx).value().is_empty()));
}

#[gpui::test]
async fn revealing_a_missing_keymap_explains_how_to_create_it_without_writing_it(
    test_cx: &mut gpui::TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("keymap.json");
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(KeymapState::with_path(path.clone()));
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1000.)));
    let reveal = window.update(|window, cx| {
        settings.update(cx, |view, cx| view.select_page(SettingsPage::Shortcuts, cx));
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Show keymap file in Finder"))
            .expect("keymap action is visible")
            .bounds()
    });
    window.simulate_click(reveal.center(), gpui::Modifiers::default());
    window
        .condition(&settings, |view, _| {
            view.notice.as_ref().is_some_and(|(action, message)| {
                action.is_none() && message == "Change a shortcut first to create your keymap file."
            })
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("settings-notice").is_some());
    assert!(!path.exists(), "revealing must not create a keymap");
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

    window.simulate_keystrokes("cmd-\\");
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
