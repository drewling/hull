use super::*;

#[gpui::test]
fn seat_control_shortcut_and_unavailable_action_keep_shell_keyboard_live(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime executor");
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Shortcut test",
    );
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                },
            )
        });
        let composer = cx.new(|cx| {
            crate::shell::runtime_data::new_work::NewWorkComposer::new_closed_for_test(
                data.clone(),
                shell.downgrade(),
                window,
                cx,
            )
        });
        assert!(!composer.read(cx).is_open());
        shell.update(cx, |shell, _| shell.new_work = Some(composer));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.destination = super::AppDestination::Seats;
            shell.focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("cmd-shift-t");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        assert_eq!(
            shell.read(cx).palette_notice.as_deref(),
            Some("Select an available seat to control")
        );
        shell.update(cx, |shell, cx| {
            let seat_id = shell.snapshot.seats[0].id.clone();
            shell.snapshot.seats[0].status = AppSeatStatus::Running;
            shell
                .palette
                .replace_items(crate::palette::app_palette_results_with_control(
                    &shell.snapshot,
                    Some(&seat_id),
                    None,
                    Some(ControlActionState {
                        presentation: ControlPresentation::TakingControl,
                        can_take_control: false,
                        can_hand_back_control: false,
                    }),
                ));
            shell.palette.set_query("hand");
            shell.palette.open();
            shell.focus_handle.focus(window, cx);
        });
    });

    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        assert!(shell.read(cx).palette.is_open());
        assert_eq!(
            shell.read(cx).palette_notice.as_deref(),
            Some("You don't have control yet")
        );
        assert!(shell.read(cx).focus_handle.contains_focused(window, cx));
    });
    window.simulate_keystrokes("escape cmd-k");
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).palette.is_open());
    });
}

fn seat_detail_focus_fixture() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::shell::runtime_data::RuntimeProjectData,
    hull_core::SeatView,
    crate::fixtures::AppSnapshot,
) {
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime executor");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateProject {
            command_id: hull_core::CommandId::new(),
            project,
            name: "Focus test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("create test project");
    executor
        .block_on(runtime.submit(hull_runtime::RuntimeCommand::CreateSeat {
            command_id: hull_core::CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".to_owned(),
            role: "implementer".to_owned(),
        }))
        .expect("create test seat");
    let runtime_seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .expect("load test seat")
        .seats
        .into_iter()
        .next()
        .expect("test seat exists");
    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Focus test",
    );
    let mut fixture = fixture_snapshot(AppScreen::NoSeats);
    fixture.screen = AppScreen::Populated;
    fixture.project_name = Some("Focus test".to_owned());
    fixture.seats.push(AppSeat {
        id: seat_id.to_string(),
        name: "Builder".to_owned(),
        current_task: None,
        pod: None,
        status: AppSeatStatus::Idle,
        age: String::new(),
        activity_detail: String::new(),
        held: None,
    });
    (root, executor, data, runtime_seat, fixture)
}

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
fn toggle_sidebar_dispatch_matches_full_custom_chords(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
    keymap
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("ctrl-b".to_owned()),
        )
        .expect("bind Control-B");
    test_cx.update(|cx| cx.set_global(keymap.clone()));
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

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.focus_handle.focus(window, cx));
    });
    let initial = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });

    window.simulate_keystrokes("ctrl-b");
    let after_control = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });
    assert_ne!(after_control, initial);

    keymap
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("alt-b".to_owned()),
        )
        .expect("bind Alt-B");
    window.update(|_, cx| cx.set_global(keymap));
    window.simulate_keystrokes("alt-b");
    let after_alt = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        (
            shell.ui.roster.sidebar_overlay,
            shell.ui.roster.wide_sidebar_visibility,
        )
    });
    assert_eq!(after_alt, initial);
}

#[gpui::test]
fn opening_settings_does_not_focus_filter_until_commanded(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        assert!(shell.destination == super::AppDestination::Settings);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings creates the Shortcuts view")
            .clone();
        assert!(!shortcuts.update(cx, |view, cx| view.filter_has_focus(window, cx)));
    });

    window.simulate_keystrokes("cmd-f");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let shell = shell.read(cx);
        let shortcuts = shell
            .shortcuts_view
            .as_ref()
            .expect("Settings keeps the Shortcuts view mounted")
            .clone();
        assert!(shortcuts.update(cx, |view, cx| view.filter_has_focus(window, cx)));
    });
}

fn tab_until_focused(window: &mut gpui::VisualTestContext, focus: &FocusHandle, label: &str) {
    let mut path = vec![window.update(|window, cx| format!("{:?}", window.focused(cx)))];
    for _ in 0..128 {
        window.simulate_keystrokes("tab");
        let current = window.update(|window, cx| format!("{:?}", window.focused(cx)));
        let focused = window.update(|window, _| focus.is_focused(window));
        if focused {
            return;
        }
        if path.last() != Some(&current) {
            path.push(current);
        }
    }
    panic!("Tab did not reach {label}; focused-handle path: {path:?}");
}

#[gpui::test]
fn rendered_shortcut_activation_targets_the_tab_focused_chip(test_cx: &mut gpui::TestAppContext) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::with_path(path.clone()));
    });
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });
    window.update(|window, _| window.resize(gpui::size(gpui::px(1200.), gpui::px(800.))));

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|_, cx| {
        harness.read(cx).shell.read(cx).destination == super::AppDestination::Settings
    }));
    let focus_filter = |window: &mut gpui::Window, cx: &mut gpui::App| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            if let Some(view) = shell.shortcuts_view.as_ref() {
                view.update(cx, |view, cx| view.focus_filter(window, cx));
            }
        });
    };
    window.update(|window, cx| focus_filter(window, cx));
    assert!(window.update(|window, cx| {
        let shortcuts = harness.read(cx).shell.read(cx).shortcuts_view.clone();
        shortcuts.is_some_and(|view| view.update(cx, |view, cx| view.filter_has_focus(window, cx)))
    }));
    window.update(|window, cx| window.draw(cx).clear(cx));

    let first_action = crate::keymap::ACTION_BINDINGS[0].id;
    for (action, activation, recording_key, expected_chord) in [
        (
            crate::keymap::ACTION_BINDINGS[1].id,
            "enter",
            "cmd-alt-shift-z",
            "secondary-alt-shift-z",
        ),
        (
            crate::keymap::ACTION_BINDINGS[2].id,
            "space",
            "cmd-alt-shift-x",
            "secondary-alt-shift-x",
        ),
    ] {
        assert_ne!(action, first_action, "the focused chip must not be first");
        let first_chord_before = window.update(|_, cx| {
            cx.global::<crate::keymap::KeymapState>()
                .chord(first_action)
                .map(str::to_owned)
        });
        let chip_focus = window.update(|_, cx| {
            harness
                .read(cx)
                .shell
                .read(cx)
                .shortcuts_view
                .as_ref()
                .expect("Settings owns the Shortcuts view")
                .read(cx)
                .chip_focus_handle(action)
                .expect("the action has a focusable shortcut chip")
        });
        window.update(|window, cx| focus_filter(window, cx));
        tab_until_focused(window, &chip_focus, "the selected shortcut chip");
        assert!(window.update(|window, _| chip_focus.is_focused(window)));

        window.simulate_keystrokes(activation);
        window.simulate_keystrokes(recording_key);
        window.update(|window, cx| window.draw(cx).clear(cx));

        let (recorded_chord, first_chord_after) = window.update(|_, cx| {
            let keymap = cx.global::<crate::keymap::KeymapState>();
            (
                keymap.chord(action).map(str::to_owned),
                keymap.chord(first_action).map(str::to_owned),
            )
        });
        assert_eq!(recorded_chord.as_deref(), Some(expected_chord));
        assert_eq!(first_chord_after, first_chord_before);
    }
}

#[gpui::test]
fn rendered_shortcut_recording_cancels_clears_and_stops_on_click_away(
    test_cx: &mut gpui::TestAppContext,
) {
    let directory = tempfile::tempdir().expect("isolated keymap directory");
    let path = directory.path().join("keymap.json");
    let mut initial = crate::keymap::KeymapState::with_path(path.clone());
    initial
        .set(
            crate::keymap::ActionId::ToggleSidebar,
            Some("secondary-p".to_owned()),
        )
        .expect("seed the existing binding");
    let saved_initial = std::fs::read(&path).expect("seeded keymap is saved");
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::load_from_path(path.clone()));
    });
    let (_harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });

    window.simulate_keystrokes("cmd-,");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("escape");
    assert_eq!(std::fs::read(&path).unwrap(), saved_initial);
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path.clone())
            .chord(crate::keymap::ActionId::ToggleSidebar),
        Some("secondary-p")
    );

    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("backspace");
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path.clone())
            .chord(crate::keymap::ActionId::ToggleSidebar),
        None
    );

    let chip = window.debug_bounds("shortcut-chip-toggle_sidebar").unwrap();
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.simulate_click(
        gpui::point(gpui::px(12.), gpui::px(300.)),
        gpui::Modifiers::default(),
    );
    window.simulate_keystrokes("z");
    assert_eq!(
        crate::keymap::KeymapState::load_from_path(path)
            .chord(crate::keymap::ActionId::ToggleSidebar),
        None,
        "a key typed after clicking away must not become the binding"
    );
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

#[gpui::test]
fn schedule_work_palette_activation_closes_the_palette(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell
                .palette
                .replace_items(app_palette_results(&shell.snapshot, None, None));
            shell.palette.set_query("schedule");
            let schedule_work = crate::palette::PaletteResultId::Command(
                crate::palette::PaletteCommandId::ScheduleWork,
            );
            assert!(shell.palette.select_result(&schedule_work));
            shell.palette.open();
            shell.activate_palette_selection(window, cx, false);
            assert!(!shell.palette.is_open());
        });
    });
}

#[test]
fn cmd_shift_s_schedules_only_on_a_fresh_platform_shortcut() {
    assert!(is_schedule_shortcut(true, true, "s", false));
    assert!(is_schedule_shortcut(true, true, "S", false));
    assert!(!is_schedule_shortcut(true, false, "s", false));
    assert!(!is_schedule_shortcut(false, true, "s", false));
    assert!(!is_schedule_shortcut(true, true, "x", false));
    assert!(!is_schedule_shortcut(true, true, "s", true));
}

#[test]
fn cmd_shift_t_toggles_seat_control_only_on_a_fresh_platform_shortcut() {
    assert!(is_seat_control_shortcut(true, true, "t", false));
    assert!(is_seat_control_shortcut(true, true, "T", false));
    assert!(!is_seat_control_shortcut(true, false, "t", false));
    assert!(!is_seat_control_shortcut(false, true, "t", false));
    assert!(!is_seat_control_shortcut(true, true, "x", false));
    assert!(!is_seat_control_shortcut(true, true, "t", true));
}
