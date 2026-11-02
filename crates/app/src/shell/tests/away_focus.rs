use super::*;
use crate::shell::AppDestination;

fn new_rostered_shortcuts_shell(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<PaletteActivationHarness>,
) -> gpui::Entity<super::super::AppShell> {
    cx.new(|cx| {
        super::super::AppShell::new(
            window,
            cx,
            crate::launch::AppLaunch {
                data_dir: None,
                fixture: Some(crate::fixtures::fixture_snapshot_with_seat_count(
                    crate::fixtures::AppScreen::Populated,
                    1,
                )),
                capture_decision: None,
                capture_answered: false,
                capture_retry_proposal: false,
                provider_usage_fixture: None,
            },
        )
    })
}

#[gpui::test]
fn f1_focuses_away_done_and_host_reset_keeps_escape_on_project_home(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: new_shortcuts_shell(window, cx),
    });
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    window.run_until_parked();

    window.update(|_window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::Inbox, cx);
        });
    });
    window.simulate_keystrokes("f1");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::AwayBriefing);
        let done_focus = shell
            .away
            .done_focus()
            .expect("rendered Away briefing should expose its Done button focus handle");
        assert!(done_focus.contains_focused(window, cx));
    });

    window.simulate_keystrokes("shift-escape");
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).destination == AppDestination::AwayBriefing);
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_overlay(window, true, cx);
        });
    });
    window.run_until_parked();
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::AwayBriefing);
        assert!(!shell.ui.roster.sidebar_overlay);
    });

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, super::super::AppShell::initialize_away);
    });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::AwayBriefing);
        let done_focus = shell
            .away
            .done_focus()
            .expect("host reset should keep a mounted Done focus target");
        assert!(done_focus.contains_focused(window, cx));
    });

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::ProjectHome);
    });
}

#[gpui::test]
fn successful_away_retry_returns_focus_to_done(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_failed_away_capture_for_test());
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("tab");
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Retry")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                })
        );
    });

    let space = gpui::Keystroke::parse("space").expect("valid Space key");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: space });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.away_capture_retry_loaded_rows_for_test());
        let done_focus = shell
            .away
            .done_focus()
            .expect("rendered Away briefing should expose its Done button focus handle");
        assert_eq!(window.focused(cx), Some(done_focus));
    });
}

#[gpui::test]
fn failed_away_briefing_exposes_retry_in_wide_and_compact_sidebars(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_failed_away_capture_for_test());
        PaletteActivationHarness { shell }
    });

    for width in [900.0, 500.0] {
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });

        let retry_is_discoverable = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.label() == Some("Retry latest Away briefing")
                })
        });
        assert!(
            retry_is_discoverable,
            "missing Retry action at width {width}"
        );
    }
    drop(harness);
}

#[gpui::test]
fn reopening_failed_partial_briefing_retries_with_retained_context(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_partial_away_capture_for_test());
        PaletteActivationHarness { shell }
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let (interval, request_id) = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let state = shell.away_recovery_state_for_test();
        assert!(state.0.is_some(), "partial briefing retains its interval");
        assert!(state.1, "partial briefing starts in the failed state");
        assert!(shell.away_retry_has_loaded_page_for_test());
        (state.0, state.4)
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.open_away_briefing(window, cx));
    });

    let retried = window.update(|_, cx| {
        harness
            .read(cx)
            .shell
            .read(cx)
            .away_recovery_state_for_test()
    });
    assert_eq!(retried.0, interval, "retry keeps the returned interval");
    assert!(
        retried.4 > request_id,
        "retry requests the failed page again"
    );
    assert!(window.update(|_, cx| {
        harness
            .read(cx)
            .shell
            .read(cx)
            .away_retry_has_loaded_page_for_test()
    }));
    drop(harness);
}

#[gpui::test]
fn partial_away_retry_focuses_done_while_loading(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_partial_away_capture_for_test());
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        let done_focus = shell
            .away
            .done_focus()
            .expect("rendered Away briefing should expose its Done button focus handle");
        assert_eq!(window.focused(cx), Some(done_focus));
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);

        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.label() == Some("Open decision")
                && snapshot.role() == Some(gpui::Role::Button)
                && snapshot.focused() == Some(true)
        }));
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);

        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.label() == Some("Retry")
                && snapshot.role() == Some(gpui::Role::Button)
                && snapshot.focused() == Some(true)
        }));
    });

    let space = gpui::Keystroke::parse("space").expect("valid Space key");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: space });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.away_capture_page_loading_for_test());
        let done_focus = shell
            .away
            .done_focus()
            .expect("rendered Away briefing should expose its Done button focus handle");
        assert_eq!(window.focused(cx), Some(done_focus));
    });
}

#[gpui::test]
fn enter_on_focused_away_retry_runs_without_navigating_to_roster(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_rostered_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_failed_away_capture_for_test());
        PaletteActivationHarness { shell }
    });
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Retry")
                        && snapshot.role() == Some(gpui::Role::Button)
                        && snapshot.focused() == Some(true)
                }),
            "Retry must be genuinely focused before Enter"
        );
        assert!(
            harness
                .read(cx)
                .shell
                .read(cx)
                .main_content_focus
                .contains_focused(window, cx),
            "focused Away Retry must belong to the main-content focus scope"
        );
    });

    let enter = gpui::Keystroke::parse("enter").expect("valid Enter key");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::AwayBriefing);
        assert!(shell.away_capture_retry_loaded_rows_for_test());
    });
}

#[gpui::test]
fn enter_on_focused_away_load_more_loads_page_without_navigating_to_roster(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_rostered_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_partial_away_capture_for_test());
        PaletteActivationHarness { shell }
    });
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });

    for (expected_label, expected_key) in [
        ("Open decision", "open decision"),
        ("Retry", "retry"),
        ("Load more", "load more"),
    ] {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .any(|snapshot| {
                        snapshot.label() == Some(expected_label)
                            && snapshot.role() == Some(gpui::Role::Button)
                            && snapshot.focused() == Some(true)
                    }),
                "{expected_key} must be genuinely focused before continuing"
            );
            assert!(
                harness
                    .read(cx)
                    .shell
                    .read(cx)
                    .main_content_focus
                    .contains_focused(window, cx),
                "focused Away controls must belong to the main-content focus scope"
            );
        });
    }

    let enter = gpui::Keystroke::parse("enter").expect("valid Enter key");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::AwayBriefing);
        assert!(shell.away_capture_page_loading_for_test());
    });
}

#[gpui::test]
fn enter_on_focused_roster_seat_still_navigates_from_away(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_rostered_shortcuts_shell(window, cx);
        shell.update(cx, |shell, _| shell.prepare_failed_away_capture_for_test());
        PaletteActivationHarness { shell }
    });
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    window.run_until_parked();
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.toggle_sidebar_overlay(window, true, cx);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.ui.roster.sidebar_overlay);
        assert!(shell.overlay_focus_handle.is_focused(window));
    });

    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::Seats);
        assert_eq!(shell.selected_index, Some(0));
        assert!(!shell.ui.roster.sidebar_overlay);
    });
}
