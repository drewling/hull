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
