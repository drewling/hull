use crate::keymap::{self, ActionId, KeymapState};
use gpui::{Context, Window};

use super::NewWorkComposer;

pub(super) fn matches_start_work_press_enter(
    secondary: bool,
    shift: bool,
    state: &KeymapState,
) -> bool {
    let Some(chord) = state.chord(ActionId::StartWork) else {
        return false;
    };
    let Ok(keystroke) = gpui::Keystroke::parse(chord) else {
        return false;
    };
    let modifiers = keystroke.modifiers;
    keystroke.key.eq_ignore_ascii_case("enter")
        && modifiers.secondary() == secondary
        && modifiers.shift == shift
        && !modifiers.control
        && !modifiers.alt
        && !modifiers.function
}

impl NewWorkComposer {
    fn handle_start_work_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matched = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if matched {
            if !event.is_held {
                self.begin_submit(cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_capture_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Dictation sees the key first: its shortcut, and Escape while it is recording.
        if let Some(dictation) = self.dictation(cx)
            && dictation.update(cx, |dictation, cx| dictation.key_down(event, true, cx))
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let starts_work = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if starts_work {
            if self.dictation_active(cx) {
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            self.handle_start_work_key_down(event, window, cx);
            return;
        }
        if event.keystroke.key.eq_ignore_ascii_case("escape") {
            self.close(window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}
