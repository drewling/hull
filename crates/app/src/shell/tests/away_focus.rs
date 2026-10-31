use super::*;
use crate::shell::AppDestination;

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
