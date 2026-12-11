use gpui::{AppContext as _, Context, Focusable, Window};
use std::{cell::Cell, rc::Rc};

use crate::keymap::{self, ActionId, KeymapState};

use super::{SettingsPage, SettingsView};
use crate::toast_stack::{Notice, ToastWindowExt as _};

struct ShortcutSaveToast;

#[derive(Clone)]
pub(super) enum ShortcutSaveIntent {
    Set(ActionId, Option<String>),
    Reset(ActionId),
    RestoreDefaults,
}

#[derive(PartialEq, Eq)]
enum KeymapDiskSnapshot {
    Missing,
    Present(Vec<u8>),
}

pub(super) struct ShortcutSaveFailure {
    intent: ShortcutSaveIntent,
    base: KeymapState,
    disk: Option<KeymapDiskSnapshot>,
    pub(super) dismissed: Cell<bool>,
}

fn keymap_disk_snapshot(path: &std::path::Path) -> Option<KeymapDiskSnapshot> {
    match std::fs::read(path) {
        Ok(bytes) => Some(KeymapDiskSnapshot::Present(bytes)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Some(KeymapDiskSnapshot::Missing)
        }
        Err(_) => None,
    }
}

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
        self.clear_shortcut_save_failure(window, cx);
        self.recording = Some(id);
        if id == ActionId::QuickEntry {
            // The system shortcut would swallow the keys being recorded.
            crate::quick_entry::suspend_hotkey(cx);
        }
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

    /// Ends recording; a system-wide shortcut released for the recorder is registered again.
    pub(super) fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take() == Some(ActionId::QuickEntry) {
            crate::quick_entry::sync_hotkey(cx);
        }
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub(crate) fn cancel_recording_for_pointer_down(&mut self, cx: &mut Context<Self>) {
        if self.is_recording() {
            self.stop_recording(cx);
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
        if self.is_recording() {
            self.stop_recording(cx);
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
            self.stop_recording(cx);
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
            self.stop_recording(cx);
            self.notice = None;
            cx.notify();
            return;
        }
        if matches!(key.to_ascii_lowercase().as_str(), "backspace" | "delete") {
            self.set_shortcut(recording, None, window, cx);
            return;
        }
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "shift" | "control" | "alt" | "cmd" | "win" | "super" | "meta"
        ) {
            return;
        }
        let chord = event.keystroke.unparse(if cfg!(windows) {
            gpui::OperatingSystem::Windows
        } else {
            gpui::OperatingSystem::Mac
        });
        self.set_shortcut(recording, Some(chord), window, cx);
    }

    /// Save a new chord (or clear it). A chord another action already uses is
    /// refused and the row says which action has it.
    pub(super) fn set_shortcut(
        &mut self,
        id: ActionId,
        chord: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_shortcut_save_failure(window, cx);
        let taken = chord
            .as_deref()
            .and_then(|chord| crate::keymap::parse_chord(chord).ok())
            .and_then(|parsed| cx.global::<KeymapState>().conflicting_action(id, &parsed));
        let validation = match taken {
            Some(other) => Err(format!(
                "Already used by {}",
                keymap::binding(other).map_or("another action", |item| item.label)
            )),
            None => cx.global::<KeymapState>().validate(id, chord.as_deref()),
        };
        self.stop_recording(cx);
        // macOS has the last say on the system-wide shortcut. If it refuses the new one, the old one
        // stays saved and registered, and the row says so.
        #[cfg(target_os = "macos")]
        let validation = validation.and_then(|()| match (id, chord.as_deref()) {
            (ActionId::QuickEntry, Some(chord)) => crate::quick_entry::register_hotkey(chord)
                .map_err(|error| {
                    let held = crate::quick_entry::sync_hotkey(cx);
                    match keymap::display_state_chord(id, cx.global::<KeymapState>()) {
                        Some(current) if held => {
                            format!("{error} {current} still opens Quick Entry.")
                        }
                        _ => error,
                    }
                }),
            _ => Ok(()),
        });
        if let Err(error) = validation {
            self.notice = Some((Some(id), error));
            cx.notify();
            return;
        }
        self.save_shortcut(ShortcutSaveIntent::Set(id, chord), window, cx);
    }

    fn clear_shortcut_save_failure(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.shortcut_save_failure.take().is_some() {
            window.remove_toast::<ShortcutSaveToast>(cx);
        }
    }

    pub(super) fn save_shortcut(
        &mut self,
        intent: ShortcutSaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_shortcut_save_failure(window, cx);
        self.notice = None;
        let base = cx.global::<KeymapState>().clone();
        let disk = keymap_disk_snapshot(&base.file_path).filter(|disk| {
            base.matches_disk(match disk {
                KeymapDiskSnapshot::Missing => None,
                KeymapDiskSnapshot::Present(bytes) => Some(bytes),
            })
        });
        let result = match &intent {
            ShortcutSaveIntent::Set(id, chord) => {
                cx.global_mut::<KeymapState>().set(*id, chord.clone())
            }
            ShortcutSaveIntent::Reset(id) => cx.global_mut::<KeymapState>().reset(*id),
            ShortcutSaveIntent::RestoreDefaults => {
                cx.global_mut::<KeymapState>().restore_defaults()
            }
        };
        // Registered either way, so macOS never holds a chord the keymap did not save.
        crate::quick_entry::sync_hotkey(cx);
        if result.is_ok() {
            crate::menus::install(cx);
        } else {
            let failure = Rc::new(ShortcutSaveFailure {
                intent,
                base,
                disk,
                dismissed: Cell::new(false),
            });
            self.shortcut_save_failure = Some(failure.clone());
            self.show_shortcut_save_failure(failure, window, cx);
        }
        cx.notify();
    }

    fn show_shortcut_save_failure(
        &self,
        failure: Rc<ShortcutSaveFailure>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        let dismiss_view = view.clone();
        let dismiss_failure = failure.clone();
        window.push_toast(
            Notice::error()
                .id::<ShortcutSaveToast>()
                .message("Couldn’t save shortcut settings.")
                .with_dismiss("dismiss-shortcut-save")
                .on_dismiss(move |_, cx| {
                    drop(dismiss_view.update(cx, |view, cx| {
                        if view
                            .shortcut_save_failure
                            .as_ref()
                            .is_some_and(|live| Rc::ptr_eq(live, &dismiss_failure))
                        {
                            dismiss_failure.dismissed.set(true);
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, cx| {
                    let view = view.clone();
                    let failure = failure.clone();
                    let notice = cx.weak_entity();
                    crate::theme::toast_retry("retry-shortcut-save").on_click(
                        move |_, window, cx| {
                            drop(view.update(cx, |view, cx| {
                                if failure.dismissed.get()
                                    || !view
                                        .shortcut_save_failure
                                        .as_ref()
                                        .is_some_and(|live| Rc::ptr_eq(live, &failure))
                                {
                                    return;
                                }
                                if window.last_input_was_keyboard() {
                                    view.focus.focus(window, cx);
                                }
                                notice
                                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                                    .ok();
                                view.retry_shortcut_save(&failure, window, cx);
                            }));
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn retry_shortcut_save(
        &mut self,
        failure: &Rc<ShortcutSaveFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .shortcut_save_failure
            .as_ref()
            .is_some_and(|live| Rc::ptr_eq(live, failure))
        {
            return;
        }
        let current = cx.global::<KeymapState>();
        if current != &failure.base
            || failure.disk.is_none()
            || keymap_disk_snapshot(&current.file_path) != failure.disk
        {
            self.clear_shortcut_save_failure(window, cx);
            self.notice = Some((
                None,
                "Couldn’t verify the keymap. Review it before trying again.".to_owned(),
            ));
            cx.notify();
            return;
        }
        self.save_shortcut(failure.intent.clone(), window, cx);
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
            self.set_shortcut(id, None, window, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if keymap::has_secondary_modifier(event.keystroke.modifiers)
            && event.keystroke.key.eq_ignore_ascii_case("f")
        {
            self.focus_filter(window, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn reset(&mut self, id: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == SettingsPage::Shortcuts {
            self.save_shortcut(ShortcutSaveIntent::Reset(id), window, cx);
        }
    }

    pub(super) fn reveal_keymap_file(&mut self, cx: &mut Context<Self>) {
        let path = cx.global::<KeymapState>().file_path.clone();
        let reveal = cx.background_spawn(async move {
            match path.try_exists() {
                Ok(false) => Err("Change a shortcut first to create your keymap file."),
                #[cfg(target_os = "macos")]
                Ok(true)
                    if std::process::Command::new("/usr/bin/open")
                        .arg("-R")
                        .arg(path)
                        .output()
                        .is_ok_and(|output| output.status.success()) =>
                {
                    Ok(None)
                }
                #[cfg(not(target_os = "macos"))]
                Ok(true) => Ok(Some(path)),
                _ => Err("Couldn’t show the keymap file."),
            }
        });
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result: Result<Option<std::path::PathBuf>, &'static str> = reveal.await;
            // The settings view may already have closed.
            this.update(cx, |view, cx| match result {
                Ok(Some(path)) => cx.reveal_path(&path),
                Ok(None) => {}
                Err(message) => {
                    view.notice = Some((None, message.to_owned()));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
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
