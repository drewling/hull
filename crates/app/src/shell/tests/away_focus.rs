use super::*;

#[gpui::test]
fn opening_away_briefing_focuses_done(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, mut window) = test_cx.add_window_view(|window, cx| {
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
        let done_focus = window
            .with_id("away-briefing-scroll", |window| {
                window.with_id(
                    std::any::type_name::<gpui_component::button::Button>(),
                    |window| {
                        window
                            .use_keyed_state("away-briefing-dismiss", cx, |_, cx| cx.focus_handle())
                    },
                )
            })
            .read(cx)
            .clone();
        assert!(
            window.focused(cx) == Some(done_focus),
            "opening Away briefing should focus its Done button"
        );
    });
}
