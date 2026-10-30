use super::*;

#[gpui::test]
fn opening_away_briefing_focuses_done(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.open_away_briefing(window, cx));
        window.draw(cx).clear(cx);
    });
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
        assert!(
            window.focused(cx) == Some(done_focus),
            "opening Away briefing should focus its Done button"
        );
    });
}

#[gpui::test]
fn successful_away_capture_retry_returns_focus_to_done(test_cx: &mut gpui::TestAppContext) {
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
fn partial_away_retry_moves_focus_to_done_while_loading(test_cx: &mut gpui::TestAppContext) {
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
        let open_decision_focused = snapshots.iter().any(|snapshot| {
            snapshot.label() == Some("Open decision")
                && snapshot.role() == Some(gpui::Role::Button)
                && snapshot.focused() == Some(true)
        });
        assert!(
            open_decision_focused,
            "focusable GPUI elements after one Tab from Done: {snapshots:#?}"
        );
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);

        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry")
                    && snapshot.role() == Some(gpui::Role::Button)
                    && snapshot.focused() == Some(true)
            }),
            "focusable GPUI elements after the next Tab from Open decision: {snapshots:#?}"
        );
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
