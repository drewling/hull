use super::*;

#[gpui::test]
fn rebinding_command_palette_moves_the_shortcut_to_the_new_key(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(
            crate::keymap::ActionId::OpenCommandPalette,
            Some("secondary-p".to_owned()),
        )
        .expect("persist test shortcut");
    test_cx.update(|cx| cx.set_global(keymap));

    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                },
            )
        }),
    });

    window.simulate_keystrokes("cmd-k");
    window.update(|_, cx| {
        assert!(!harness.read(cx).shell.read(cx).palette.is_open());
    });
    window.simulate_keystrokes("cmd-p");
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).palette.is_open());
    });
}

#[gpui::test]
fn command_palette_control_n_and_control_p_move_between_results(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                },
            )
        }),
    });

    window.simulate_keystrokes("cmd-k");
    let initial_selection = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        assert!(shell.palette.is_open());
        shell
            .palette
            .selected_id()
            .cloned()
            .expect("the populated palette selects an available result")
    });

    window.simulate_keystrokes("ctrl-n");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_ne!(
            shell.read(cx).palette.selected_id(),
            Some(&initial_selection),
            "Control-N moves to the next palette result"
        );
    });

    window.simulate_keystrokes("ctrl-p");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_eq!(
            shell.read(cx).palette.selected_id(),
            Some(&initial_selection),
            "Control-P moves back to the prior palette result"
        );
    });
}

#[gpui::test]
fn rendered_shortcut_recording_preserves_tab_traversal_and_accepts_modified_tab(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::with_path(path)));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("ctrl-tab");

    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned())
    );

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    let focused_before_tab = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    window.simulate_keystrokes("tab");
    let normal_tab_focus = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    assert_ne!(normal_tab_focus, focused_before_tab);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("tab");
    let (recording, focused_after_tab) = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings owns the Shortcuts view");
        (
            shortcuts.read(cx).is_recording(),
            format!("{:?}", window.focused(cx)),
        )
    });
    assert!(!recording, "Tab cancels recording");
    assert_eq!(
        focused_after_tab, normal_tab_focus,
        "Tab during recording follows normal forward traversal"
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned()),
        "Tab does not replace the saved binding"
    );

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    let focused_before_shift_tab = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    window.simulate_keystrokes("shift-tab");
    let normal_shift_tab_focus = window.update(|window, cx| format!("{:?}", window.focused(cx)));
    assert_ne!(normal_shift_tab_focus, focused_before_shift_tab);

    let chip = window
        .debug_bounds("shortcut-chip-toggle_sidebar")
        .expect("Toggle Sidebar has a rendered key field");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("shift-tab");
    let (recording, focused_after_shift_tab) = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings owns the Shortcuts view");
        (
            shortcuts.read(cx).is_recording(),
            format!("{:?}", window.focused(cx)),
        )
    });
    assert!(!recording, "Shift-Tab cancels recording");
    assert_eq!(
        focused_after_shift_tab, normal_shift_tab_focus,
        "Shift-Tab during recording follows normal backward traversal"
    );
    assert_eq!(
        window.update(|_, cx| cx
            .global::<crate::keymap::KeymapState>()
            .chord(crate::keymap::ActionId::ToggleSidebar)
            .map(str::to_owned)),
        Some("ctrl-tab".to_owned()),
        "Shift-Tab does not replace the saved binding"
    );
}

#[gpui::test]
fn rendered_shortcut_reset_persists_across_reload(test_cx: &mut gpui::TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the customized binding");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone()));
    });
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let reset = window
        .debug_bounds("shortcut-reset-toggle_sidebar")
        .expect("customized row exposes Reset");
    window.simulate_click(reset.center(), gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        !window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .shortcuts_view
                .as_ref()
                .expect("Settings keeps the Shortcuts view")
                .read(cx)
                .is_recording()
        }),
        "Reset does not bubble into starting a new recording"
    );
    let reloaded = crate::keymap::KeymapState::load_from_path(path.clone());
    assert_eq!(
        reloaded.chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-\\")
    );
}
