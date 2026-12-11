//! Page zoom for the main window. The View menu and its shortcuts step the whole interface through
//! fixed sizes; the chosen size is saved in preferences and restored at launch.

use super::AppShell;
use crate::keymap::{self, ActionId, KeymapState};
use crate::voice_preferences::VoicePreferences;
use gpui::{Context, KeyDownEvent, Window};

const ZOOM_LEVELS: [f32; 7] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5];
const NORMAL_ZOOM: f32 = 1.0;

#[derive(Clone, Copy)]
pub(super) enum ZoomStep {
    In,
    Out,
    Reset,
}

/// Opens a window at the saved zoom, kept within the levels the menu offers.
pub(super) fn restore_zoom(window: &mut Window, cx: &gpui::App) {
    if let Some(preferences) = cx.try_global::<VoicePreferences>() {
        window.set_zoom(
            preferences
                .ui_zoom
                .clamp(ZOOM_LEVELS[0], ZOOM_LEVELS[ZOOM_LEVELS.len() - 1]),
        );
    }
}

impl AppShell {
    pub(super) fn zoom(&mut self, step: ZoomStep, window: &mut Window, cx: &mut Context<Self>) {
        let current = window.zoom();
        let next = match step {
            ZoomStep::In => ZOOM_LEVELS.iter().find(|level| **level > current + 0.001),
            ZoomStep::Out => ZOOM_LEVELS
                .iter()
                .rev()
                .find(|level| **level < current - 0.001),
            ZoomStep::Reset => Some(&NORMAL_ZOOM),
        };
        let Some(&next) = next else { return };
        window.set_zoom(next);
        if cx.has_global::<VoicePreferences>()
            && let Err(error) = cx.global_mut::<VoicePreferences>().set_ui_zoom(next)
        {
            tracing::warn!(%error, "could not save the zoom level");
        }
        cx.notify();
    }

    pub(super) fn handle_zoom_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = cx.try_global::<KeymapState>() else {
            return false;
        };
        // Zoom in is shown as ⌘+, which is typed as ⌘= as well.
        let equals = event.keystroke.key == "="
            && event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !state.is_customized(ActionId::ZoomIn);
        let step = if equals || keymap::matches_state(event, ActionId::ZoomIn, state) {
            ZoomStep::In
        } else if keymap::matches_state(event, ActionId::ZoomOut, state) {
            ZoomStep::Out
        } else if keymap::matches_state(event, ActionId::ResetZoom, state) {
            ZoomStep::Reset
        } else {
            return false;
        };
        self.zoom(step, window, cx);
        window.prevent_default();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::startup_tests::{controlled_shell, scratch_launch};

    #[gpui::test]
    async fn shortcuts_zoom_the_window_and_the_level_is_saved(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        cx.update(|cx| cx.set_global(VoicePreferences::load(Some(root.path()))));
        let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
        let launch = scratch_launch(root.path(), &shell_path);
        let (shell, window) =
            cx.add_window_view(move |window, cx| AppShell::new(window, cx, launch));
        window
            .condition(&shell, |shell, _| shell.destination_restore_finished)
            .await;
        window.update(|window, cx| {
            shell.read(cx).focus_handle.clone().focus(window, cx);
            window.draw(cx).clear(cx);
        });
        let zoom = |window: &mut gpui::VisualTestContext| window.update(|window, _| window.zoom());

        window.simulate_keystrokes("cmd-=");
        assert_eq!(zoom(window), 1.1, "cmd-= zooms in");
        window.simulate_keystrokes("cmd-+");
        assert_eq!(zoom(window), 1.2, "cmd-+ zooms in");
        window.simulate_keystrokes("cmd--");
        assert_eq!(zoom(window), 1.1);
        let saved = std::fs::read_to_string(root.path().join("preferences.json")).unwrap();
        assert!(saved.contains("\"ui_zoom\""), "{saved}");
        window.simulate_keystrokes("cmd-0");
        assert_eq!(zoom(window), 1.0, "cmd-0 returns to normal size");
        for _ in 0..20 {
            window.simulate_keystrokes("cmd--");
        }
        assert_eq!(zoom(window), 0.8, "zooming out stops at the smallest size");
    }
}
