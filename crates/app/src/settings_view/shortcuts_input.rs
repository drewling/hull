use gpui::{AppContext as _, Context, Focusable, Keystroke, Window};

use crate::keymap::{self, ActionId, KeymapState};

use super::{SettingsPage, SettingsView};

#[cfg(test)]
mod tests;

impl SettingsView {
    pub(super) fn start_recording(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != SettingsPage::Shortcuts {
            return;
        }
        self.recording = Some(id);
        self.selected = Some(id);
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Cmd-F: the filter only exists on the Shortcuts page, so open it first and focus once it has drawn.
    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous_focus = window.focused(cx);
        self.select_page(SettingsPage::Shortcuts, cx);
        if let Some(request) = self.filter_focus_request.take() {
            request.cancel();
        }
        let request = tokio_util::sync::CancellationToken::new();
        self.filter_focus_request = Some(request.clone());
        cx.on_next_frame(window, move |this, window, cx| {
            if request.is_cancelled() {
                return;
            }
            this.filter_focus_request = None;
            let focused = window.focused(cx);
            if this.page == SettingsPage::Shortcuts
                && (focused.is_none() || focused == previous_focus)
            {
                this.filter
                    .update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
            }
        });
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub(crate) fn cancel_recording_for_pointer_down(&mut self, cx: &mut Context<Self>) {
        if self.is_recording() {
            self.recording = None;
            cx.notify();
        }
    }

    pub(crate) fn intercept_recording_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_recording() {
            self.key_down(event, window, cx);
        }
    }

    pub(crate) fn filter_has_focus(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn focused_chip(&self, window: &Window) -> Option<ActionId> {
        self.chip_focus
            .iter()
            .find_map(|(id, focus)| focus.is_focused(window).then_some(*id))
    }

    pub(super) fn move_settings_focus(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.take().is_some() {
            self.notice = None;
            cx.notify();
        }
        let handled = self.learned.as_ref().is_some_and(|view| {
            view.read(cx).contains_focus(window, cx)
                && view.update(cx, |view, cx| {
                    view.move_evidence_focus(backwards, window, cx)
                })
        });
        if !handled {
            if backwards {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
        }
        window.prevent_default();
    }

    pub(super) fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(recording) = self.recording {
            self.record_shortcut_key(recording, event, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.handle_nav_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self
            .learned
            .as_ref()
            .is_some_and(|view| view.read(cx).contains_focus(window, cx))
        {
            return;
        }
        if self.page == SettingsPage::Shortcuts {
            self.navigate_shortcuts_key(event, window, cx);
        }
    }

    pub(super) fn record_shortcut_key(
        &mut self,
        recording: ActionId,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        if key.eq_ignore_ascii_case("tab")
            && !modifiers.platform
            && !modifiers.control
            && !modifiers.alt
        {
            self.recording = None;
            self.notice = None;
            if modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.notify();
            return;
        }
        if key.eq_ignore_ascii_case("escape") {
            self.recording = None;
            self.notice = None;
            cx.notify();
            return;
        }
        if matches!(key.to_ascii_lowercase().as_str(), "backspace" | "delete") {
            self.set_shortcut(recording, None, cx);
            return;
        }
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "shift" | "control" | "alt" | "cmd" | "meta"
        ) {
            return;
        }
        let mut parts = Vec::new();
        if modifiers.platform {
            parts.push("secondary".to_owned());
        }
        if modifiers.control {
            parts.push("ctrl".to_owned());
        }
        if modifiers.alt {
            parts.push("alt".to_owned());
        }
        if modifiers.shift {
            parts.push("shift".to_owned());
        }
        parts.push(key.to_ascii_lowercase());
        self.set_shortcut(recording, Some(parts.join("-")), cx);
    }

    /// Save a new chord (or clear it). A chord another action already uses is
    /// refused and the row says which action has it.
    pub(super) fn set_shortcut(
        &mut self,
        id: ActionId,
        chord: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let taken = chord
            .as_deref()
            .and_then(|chord| Keystroke::parse(chord).ok())
            .and_then(|parsed| cx.global::<KeymapState>().conflicting_action(id, &parsed));
        let result = match taken {
            Some(other) => Err(format!(
                "Already used by {}",
                keymap::binding(other).map_or("another action", |item| item.label)
            )),
            None => cx.global_mut::<KeymapState>().set(id, chord),
        };
        self.notice = result.err().map(|error| (Some(id), error));
        self.recording = None;
        cx.notify();
    }

    pub(super) fn navigate_shortcuts_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.to_ascii_lowercase();
        if key == "escape" {
            let filter_is_empty = self.filter.read(cx).value().is_empty();
            if filter_is_empty {
                window.focus(&self.list_focus, cx);
            } else {
                self.filter
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let filter_focused = self.filter_has_focus(window, cx);
        let list_navigation = matches!(key.as_str(), "up" | "down" | "home" | "end");
        if filter_focused && list_navigation {
            window.focus(&self.list_focus, cx);
        } else if filter_focused {
            return;
        }
        let visible = self.visible_actions(cx);
        let focus_target = super::navigation::keyboard_action_target(
            self.selected,
            &visible,
            self.list_focus.is_focused(window),
        );
        if let Some(selected) =
            super::navigation::select_visible_action(self.selected, &visible, &key)
        {
            self.selected = Some(selected);
            cx.notify();
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "enter" | "space")
            && let Some(id) = self.focused_chip(window).or(focus_target)
        {
            self.start_recording(id, window, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "backspace" | "delete")
            && let Some(id) = self.focused_chip(window).or(focus_target)
        {
            self.set_shortcut(id, None, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if event.keystroke.modifiers.platform && event.keystroke.key.eq_ignore_ascii_case("f") {
            self.focus_filter(window, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn reset(&mut self, id: ActionId, cx: &mut Context<Self>) {
        if self.page != SettingsPage::Shortcuts {
            return;
        }
        let result = cx.global_mut::<KeymapState>().reset(id);
        self.set_save_error(Some(id), result);
        cx.notify();
    }

    pub(super) fn reveal_keymap_file(&mut self, cx: &mut Context<Self>) {
        let path = cx.global::<KeymapState>().file_path.clone();
        let reveal = cx.background_spawn(async move {
            match path.try_exists() {
                Ok(false) => Some("Change a shortcut first to create your keymap file."),
                Ok(true)
                    if std::process::Command::new("/usr/bin/open")
                        .arg("-R")
                        .arg(path)
                        .output()
                        .is_ok_and(|output| output.status.success()) =>
                {
                    None
                }
                _ => Some("Couldn’t show the keymap file in Finder."),
            }
        });
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Some(message) = reveal.await {
                // The settings view may already have closed.
                this.update(cx, |view, cx| {
                    view.notice = Some((None, message.to_owned()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn set_save_error(&mut self, action: Option<ActionId>, result: Result<(), String>) {
        self.notice = result
            .err()
            .map(|error| (action, format!("Could not save keymap: {error}")));
    }

    pub(super) fn visible_actions(&self, cx: &Context<Self>) -> Vec<ActionId> {
        let query = normalize_query(&self.filter.read(cx).value());
        let keymap = cx.try_global::<KeymapState>().cloned().unwrap_or_default();
        keymap::ACTION_BINDINGS
            .iter()
            .filter(|binding| query.is_empty() || row_matches_query(binding, &keymap, &query))
            .map(|binding| binding.id)
            .collect()
    }
}

/// Whether a shortcut row matches a normalized filter query: its label, the chord as displayed (an unbound
/// action shows "Add shortcut") or the raw chord. The rows, keyboard navigation and notice scoping all use
/// this, so a row that is drawn is also reachable.
pub(super) fn row_matches_query(
    binding: &keymap::ActionBinding,
    keymap: &KeymapState,
    query: &str,
) -> bool {
    let display = keymap::display_state_chord(binding.id, keymap)
        .unwrap_or_else(|| "Add shortcut".to_owned());
    let raw = keymap
        .chord(binding.id)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let searchable = format!(
        "{} {} {}",
        binding.label.to_lowercase(),
        display.to_lowercase(),
        raw.replace("secondary", "cmd")
    );
    normalize_query(&searchable).contains(query)
}

pub(super) fn normalize_query(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .replace("command", "cmd")
        .replace([' ', '+', '-'], "")
}
