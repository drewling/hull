//! Local command input coverage using the existing active-provider seat fixture.

use super::{ControlPresentation, SeatView};
use gpui::{Entity, Focusable, VisualTestContext};

pub(super) async fn assert_preview_typing_stays_read_only(
    window: &mut VisualTestContext,
    view: &Entity<SeatView>,
) {
    for character in "/context".chars() {
        window.simulate_input(&character.to_string());
        assert_observing(window, view);
    }
    clear_editor(window, view);
    // Recovering a saved command must not acquire control of unrelated active work,
    // including while the command ID is only partly typed.
    for command in [
        "/compact-saved".to_owned(),
        format!("/compact-retry {}", hull_core::CommandId::new()),
    ] {
        for character in command.chars() {
            window.simulate_input(&character.to_string());
            assert_observing(window, view);
        }
        clear_editor(window, view);
    }
    // A single text insertion covers paste, including accepted surrounding whitespace.
    window.simulate_input("  /context  ");
    assert_observing(window, view);
    window.simulate_keystrokes("enter");
    window.condition(view, |view, _| view.context_open).await;
    assert_observing(window, view);
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value().trim(), "/context");
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!view.read(cx).context_open);
        assert!(view.read(cx).editor.focus_handle(cx).is_focused(window));
    });
    clear_editor(window, view);
}

fn assert_observing(window: &mut VisualTestContext, view: &Entity<SeatView>) {
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.control, ControlPresentation::Observing);
        assert!(view.control_request.is_none());
        assert!(!view.composer_sending);
    });
}

fn clear_editor(window: &mut VisualTestContext, view: &Entity<SeatView>) {
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("", window, cx);
            });
        });
    });
}
