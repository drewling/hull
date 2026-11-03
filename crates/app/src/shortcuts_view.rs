use gpui::{
    Context, FocusHandle, Focusable, InteractiveElement, Keystroke, Render, Subscription, Window,
    div, prelude::*, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    switch::Switch,
    tooltip::Tooltip,
};

use crate::{
    keymap::{self, ActionBinding, ActionId, KeymapState},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT_SM, META_SIZE, PAGE_TITLE_LINE,
        PAGE_TITLE_SIZE, SHORTCUT_ROW_HEIGHT, TITLE_SIZE, Theme, spacing,
    },
};
use std::{collections::HashMap, process::Command};

mod navigation;
mod provider_profiles;

pub(crate) struct ShortcutsView {
    filter: gpui::Entity<InputState>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    chip_focus: HashMap<ActionId, FocusHandle>,
    swap_focus: FocusHandle,
    cancel_focus: FocusHandle,
    _focus_out: Subscription,
    edit: Option<ShortcutEdit>,
    selected: Option<ActionId>,
    conflicts_only: bool,
    notice: Option<(ActionId, String)>,
    undo_state: Option<KeymapState>,
    undo_action: Option<ActionId>,
    provider_profiles: provider_profiles::ProviderProfiles,
    window_handle: gpui::AnyWindowHandle,
}

#[derive(Clone, Debug)]
enum ShortcutEdit {
    Recording(ActionId),
    Conflict {
        action: ActionId,
        chord: String,
        display: String,
        conflict: ActionId,
    },
}

impl ShortcutEdit {
    fn action(&self) -> ActionId {
        match self {
            Self::Recording(action) | Self::Conflict { action, .. } => *action,
        }
    }
}

impl ShortcutsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_handle = window.window_handle();
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by action or key"));
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        let chip_focus = keymap::ACTION_BINDINGS
            .iter()
            .map(|binding| (binding.id, cx.focus_handle()))
            .collect();
        let focus_out = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            let focus_remains_in_conflict =
                matches!(this.edit, Some(ShortcutEdit::Conflict { .. }))
                    && (this.swap_focus.is_focused(window) || this.cancel_focus.is_focused(window));
            if !focus_remains_in_conflict && this.edit.take().is_some() {
                cx.notify();
            }
        });
        Self {
            filter,
            focus,
            list_focus: cx.focus_handle().tab_stop(true),
            chip_focus,
            swap_focus: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle().tab_stop(true),
            _focus_out: focus_out,
            edit: None,
            selected: None,
            conflicts_only: false,
            notice: None,
            undo_state: None,
            undo_action: None,
            provider_profiles: provider_profiles::ProviderProfiles::default(),
            window_handle,
        }
    }

    pub(crate) fn set_provider_data(
        &mut self,
        data: Option<crate::shell::runtime_data::RuntimeHostData>,
        cx: &mut Context<Self>,
    ) {
        self.provider_profiles.set_data(data, cx);
    }

    fn start_recording(&mut self, id: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = Some(ShortcutEdit::Recording(id));
        self.selected = Some(id);
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn conflict_focus_handles(&self) -> (FocusHandle, FocusHandle) {
        (self.swap_focus.clone(), self.cancel_focus.clone())
    }

    #[cfg(test)]
    pub(crate) fn chip_focus_handle(&self, id: ActionId) -> Option<FocusHandle> {
        self.chip_focus.get(&id).cloned()
    }

    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window_focus_filter(&self.filter, window, cx);
    }

    pub(crate) fn is_recording(&self) -> bool {
        matches!(self.edit.as_ref(), Some(ShortcutEdit::Recording(_)))
    }

    pub(crate) fn cancel_recording_for_pointer_down(&mut self, cx: &mut Context<Self>) {
        if self.is_recording() {
            self.edit = None;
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

    fn focused_chip(&self, window: &Window) -> Option<ActionId> {
        self.chip_focus
            .iter()
            .find_map(|(id, focus)| focus.is_focused(window).then_some(*id))
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.edit.clone() {
            Some(ShortcutEdit::Recording(_)) => {
                self.record_shortcut_key(event, window, cx);
                cx.stop_propagation();
                return;
            }
            Some(ShortcutEdit::Conflict { .. }) => {
                let key = event.keystroke.key.to_ascii_lowercase();
                let swap_focused = self.swap_focus.is_focused(window);
                let cancel_focused = self.cancel_focus.is_focused(window);
                if key == "escape" {
                    self.cancel_edit(cx);
                    cx.stop_propagation();
                } else if key == "tab" {
                    let target = if event.keystroke.modifiers.shift {
                        if cancel_focused {
                            &self.swap_focus
                        } else {
                            &self.cancel_focus
                        }
                    } else if swap_focused {
                        &self.cancel_focus
                    } else {
                        &self.swap_focus
                    };
                    window.focus(target, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                } else if matches!(key.as_str(), "enter" | "space") {
                    if cancel_focused {
                        self.cancel_edit(cx);
                    } else if swap_focused || key == "enter" {
                        self.swap_conflict(cx);
                    }
                    cx.stop_propagation();
                } else {
                    cx.stop_propagation();
                }
                return;
            }
            None => {}
        }
        if event.keystroke.key.eq_ignore_ascii_case("tab") {
            if event.keystroke.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        self.navigate_shortcuts_key(event, window, cx);
    }

    fn record_shortcut_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ShortcutEdit::Recording(recording)) = self.edit.clone() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        if key.eq_ignore_ascii_case("tab")
            && !modifiers.platform
            && !modifiers.control
            && !modifiers.alt
        {
            self.edit = None;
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
            self.edit = None;
            self.notice = None;
            cx.notify();
            return;
        }
        if matches!(key.to_ascii_lowercase().as_str(), "backspace" | "delete") {
            self.clear_shortcut(recording, cx);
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
        let chord = parts.join("-");
        let Ok(parsed) = Keystroke::parse(&chord) else {
            self.edit = None;
            self.notice = Some((recording, "That key combination cannot be used.".to_owned()));
            cx.notify();
            return;
        };
        if let Some(conflict) = cx
            .global::<KeymapState>()
            .conflicting_action(recording, &parsed)
        {
            self.edit = Some(ShortcutEdit::Conflict {
                action: recording,
                chord,
                display: display_chord(&event.keystroke),
                conflict,
            });
            self.notice = None;
            cx.notify();
            return;
        }
        let previous = cx.global::<KeymapState>().clone();
        match cx.global_mut::<KeymapState>().set(recording, Some(chord)) {
            Ok(()) => {
                self.edit = None;
                self.notice = None;
                self.undo_state = Some(previous);
                self.undo_action = Some(recording);
            }
            Err(error) => {
                self.notice = Some((recording, format!("Could not save keymap: {error}")));
                self.edit = None;
            }
        }
        cx.notify();
    }

    fn clear_shortcut(&mut self, id: ActionId, cx: &mut Context<Self>) {
        let previous = cx.global::<KeymapState>().clone();
        let had_binding = previous.chord(id).is_some();
        let result = cx.global_mut::<KeymapState>().set(id, None);
        self.notice = result
            .err()
            .map(|error| (id, format!("Could not save keymap: {error}")));
        if self.notice.is_none() && had_binding {
            self.undo_state = Some(previous);
            self.undo_action = Some(id);
        }
        self.edit = None;
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.edit = None;
        self.notice = None;
        cx.notify();
    }

    fn swap_conflict(&mut self, cx: &mut Context<Self>) {
        let Some(ShortcutEdit::Conflict {
            action,
            chord,
            conflict,
            ..
        }) = self.edit.clone()
        else {
            return;
        };
        let previous = cx.global::<KeymapState>().clone();
        match cx.global_mut::<KeymapState>().swap(action, chord, conflict) {
            Ok(()) => {
                self.undo_state = Some(previous);
                self.undo_action = Some(action);
                self.notice = None;
                self.edit = None;
            }
            Err(error) => {
                self.notice = Some((action, format!("Could not save keymap: {error}")));
                self.edit = None;
            }
        }
        cx.notify();
    }

    fn undo_shortcut_change(&mut self, cx: &mut Context<Self>) {
        let action = self.undo_action.unwrap_or(ActionId::OpenCommandPalette);
        if let Some(previous) = self.undo_state.take() {
            let result = cx.global_mut::<KeymapState>().restore_from(&previous);
            self.set_save_error(action, result);
        }
        self.undo_action = None;
        cx.notify();
    }

    fn navigate_shortcuts_key(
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
        if let Some(selected) = navigation::select_visible_action(self.selected, &visible, &key) {
            self.selected = Some(selected);
            cx.notify();
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "enter" | "space")
            && let Some(id) = self
                .focused_chip(window)
                .or(self.selected)
                .or_else(|| visible.first().copied())
        {
            self.start_recording(id, window, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "backspace" | "delete")
            && let Some(id) = self.focused_chip(window).or(self.selected)
        {
            self.clear_shortcut(id, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if event.keystroke.modifiers.platform && event.keystroke.key.eq_ignore_ascii_case("f") {
            self.focus_filter(window, cx);
            cx.stop_propagation();
        }
    }

    fn reset(&mut self, id: ActionId, cx: &mut Context<Self>) {
        let previous = cx.global::<KeymapState>().clone();
        let result = cx.global_mut::<KeymapState>().reset(id);
        if result.is_ok() {
            self.undo_state = Some(previous);
            self.undo_action = Some(id);
        }
        self.set_save_error(id, result);
        cx.notify();
    }

    fn reveal_keymap_file(&mut self, cx: &mut Context<Self>) {
        let path = cx.global::<KeymapState>().file_path.clone();
        self.notice = reveal_keymap_file(&path).err().map(|error| {
            (
                ActionId::OpenCommandPalette,
                format!("Could not open keymap file: {error}"),
            )
        });
        cx.notify();
    }

    fn set_save_error(&mut self, action: ActionId, result: Result<(), String>) {
        self.notice = result
            .err()
            .map(|error| (action, format!("Could not save keymap: {error}")));
    }

    fn visible_actions(&self, cx: &Context<Self>) -> Vec<ActionId> {
        let query = normalize_query(&self.filter.read(cx).value());
        let keymap = cx.try_global::<KeymapState>().cloned().unwrap_or_default();
        let conflicts = keymap.conflicts();
        keymap::ACTION_BINDINGS
            .iter()
            .filter(|binding| {
                let display = keymap::display_state_chord(binding.id, &keymap).unwrap_or_default();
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
                (query.is_empty() || normalize_query(&searchable).contains(&query))
                    && (!self.conflicts_only
                        || conflicts
                            .iter()
                            .any(|(first, second)| *first == binding.id || *second == binding.id))
            })
            .map(|binding| binding.id)
            .collect()
    }
}

fn normalize_query(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .replace("command", "cmd")
        .replace(' ', "")
}

fn reveal_keymap_file(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let result = Command::new("explorer").arg("/select,").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn();
    result.map(|_| ()).map_err(|error| error.to_string())
}

fn display_chord(keystroke: &Keystroke) -> String {
    keymap::format_keystroke(keystroke)
}

fn window_focus_filter(
    filter: &gpui::Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<ShortcutsView>,
) {
    filter.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
}

impl Render for ShortcutsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let keymap = cx.try_global::<KeymapState>().cloned().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let conflicts = keymap.conflicts();
        let conflict_count = conflicts.len();
        let groups = render_shortcut_groups(self, &keymap, &theme, &weak, window, cx, &conflicts);
        let no_results = groups.is_empty();
        let show_global_undo = self.undo_state.is_some()
            && self
                .undo_action
                .is_none_or(|id| !self.visible_actions(cx).contains(&id));
        div()
            .id("settings-shortcuts-page")
            .track_focus(&self.focus)
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.key_down(event, window, cx);
            }))
            .child(
                div()
                    .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .w_full()
                    .px(px(spacing::LG))
                    .py(px(spacing::XL))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .child(render_settings_title(&theme))
                    .child(self.provider_profiles.render(&theme, cx))
                    .child(render_shortcuts_section_header(
                        keymap.file_error_line.is_none(),
                        &theme,
                        cx,
                    ))
                    .child(render_shortcut_filter(
                        &self.filter,
                        conflict_count,
                        self.conflicts_only,
                        cx,
                    ))
                    .when_some(keymap.file_error_line, |page, line| {
                        page.child(render_keymap_file_error(line, &theme, cx))
                    })
                    .when(no_results, |page| {
                        page.child(render_no_shortcut_matches(&self.filter, &theme, cx))
                    })
                    .child(
                        div()
                            .id("settings-shortcuts-list")
                            .track_focus(&self.list_focus)
                            .tab_stop(true)
                            .flex()
                            .flex_col()
                            .gap(px(spacing::LG))
                            .children(groups),
                    )
                    .child(render_voice_section(&theme, cx))
                    .when(keymap.customized(), |page| {
                        page.child(render_restore_defaults(cx))
                    })
                    .when(show_global_undo, |page| {
                        page.child(render_undo_shortcut_change(cx))
                    })
                    .when_some(self.notice.clone(), |page, (id, text)| {
                        page.child(render_shortcut_notice(id, text, &theme))
                    }),
            )
    }
}

fn render_voice_preference(theme: &Theme, cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    let enabled = cx
        .try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.hold_to_talk);
    let weak = cx.entity().downgrade();
    theme
        .list_row(
            div()
                .id("hold-to-talk-setting")
                .px(px(spacing::SM))
                .py(px(spacing::XS))
                .flex()
                .items_center()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXXS))
                        .child(div().text_size(px(BODY_SIZE)).child("Hold to talk"))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Hold the Dictate key or button to talk, release to insert. Tap still toggles dictation."),
                        ),
                )
                .child(
                    Switch::new("hold-to-talk-switch")
                        .checked(enabled)
                        .tab_stop(true)
                        .on_change(move |checked, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                let result = cx
                                    .global_mut::<crate::voice_preferences::VoicePreferences>()
                                    .set_hold_to_talk(*checked);
                                view.notice = result.err().map(|error| {
                                    (ActionId::Dictate, format!("Could not save Hold to talk: {error}"))
                                });
                                cx.notify();
                            });
                        }),
                ),
            false,
        )
}

fn render_shortcut_groups(
    view: &ShortcutsView,
    keymap: &KeymapState,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
    window: &Window,
    cx: &Context<ShortcutsView>,
    conflicts: &[(ActionId, ActionId)],
) -> Vec<gpui::Div> {
    let query = normalize_query(&view.filter.read(cx).value());
    let mut groups = Vec::new();
    for (section, bindings) in ordered_shortcut_sections() {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for binding in bindings {
            let edit = view.edit.clone().filter(|edit| edit.action() == binding.id);
            let current_display = keymap::display_state_chord(binding.id, keymap)
                .unwrap_or_else(|| "Add shortcut".to_owned());
            let display = match &edit {
                Some(ShortcutEdit::Conflict { display, .. }) => display.clone(),
                _ => current_display.clone(),
            };
            let chord = match &edit {
                Some(ShortcutEdit::Conflict { chord, .. }) => Some(chord.as_str()),
                _ => keymap.chord(binding.id),
            };
            let keystroke = chord.and_then(|chord| Keystroke::parse(chord).ok());
            let matching_conflict = conflicts
                .iter()
                .find(|(first, second)| *first == binding.id || *second == binding.id)
                .copied();
            let raw = keymap
                .chord(binding.id)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let search = normalize_query(&format!(
                "{} {} {} {}",
                binding.label.to_lowercase(),
                display.to_lowercase(),
                current_display.to_lowercase(),
                raw.replace("secondary", "cmd")
            ));
            if (!query.is_empty() && !search.contains(&query))
                || (view.conflicts_only && matching_conflict.is_none())
            {
                continue;
            }
            let separator_before = !rows.is_empty();
            rows.push(
                render_row(
                    ShortcutRow {
                        binding,
                        display,
                        keystroke,
                        conflict: matching_conflict,
                        edit,
                        selected: view.selected == Some(binding.id),
                        undo: view.undo_action == Some(binding.id),
                        notice: view
                            .notice
                            .as_ref()
                            .filter(|(notice_id, _)| *notice_id == binding.id)
                            .map(|(_, notice)| notice.as_str()),
                        separator_before,
                    },
                    keymap,
                    theme,
                    weak,
                    &ConflictFocus {
                        window,
                        swap: &view.swap_focus,
                        cancel: &view.cancel_focus,
                        chip: view.chip_focus.get(&binding.id),
                    },
                )
                .into_any_element(),
            );
        }
        if !rows.is_empty() {
            groups.push(render_group(section, rows, theme));
        }
    }
    groups
}

fn ordered_shortcut_sections() -> Vec<(&'static str, Vec<&'static ActionBinding>)> {
    let mut sections: Vec<(&'static str, Vec<&'static ActionBinding>)> = Vec::new();
    for binding in keymap::ACTION_BINDINGS {
        if let Some((_, bindings)) = sections
            .iter_mut()
            .find(|(section, _)| *section == binding.section)
        {
            bindings.push(binding);
        } else {
            sections.push((binding.section, vec![binding]));
        }
    }
    sections
}

/// `show_open_file` is false while the keymap file is malformed, because the
/// error banner below already offers the same action next to the problem.
fn render_settings_title(theme: &Theme) -> impl IntoElement {
    div()
        .text_size(px(PAGE_TITLE_SIZE))
        .line_height(px(PAGE_TITLE_LINE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child("Settings")
}

fn render_shortcuts_section_header(
    show_open_file: bool,
    theme: &Theme,
    cx: &mut Context<ShortcutsView>,
) -> impl IntoElement {
    div()
        .pt(px(spacing::MD))
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .items_start()
        .justify_between()
        .gap(px(spacing::MD))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(spacing::XXS))
                .child(render_settings_section_heading("Shortcuts", theme))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Select a shortcut, then press the new keys."),
                ),
        )
        .when(show_open_file, |header| {
            header.child(open_keymap_file_button(cx, "open-keymap-file"))
        })
}

fn open_keymap_file_button(cx: &mut Context<ShortcutsView>, id: &'static str) -> impl IntoElement {
    Button::new(id)
        .label("Open keymap file")
        .small()
        .ghost()
        .flex_shrink_0()
        .on_click(cx.listener(|this, _, _, cx| this.reveal_keymap_file(cx)))
}

pub(super) fn render_settings_section_heading(
    label: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .text_size(px(TITLE_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(label)
}

fn render_voice_section(theme: &Theme, cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    div()
        .w_full()
        .pt(px(spacing::MD))
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(render_settings_section_heading("Voice", theme))
        .child(render_voice_preference(theme, cx))
}

fn render_keymap_file_error(
    line: usize,
    theme: &Theme,
    cx: &mut Context<ShortcutsView>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .bg(theme.raised)
        .text_color(theme.text)
        .child(format!(
            "Your keymap file has an error on line {line}. Hull is using the default shortcuts."
        ))
        .child(open_keymap_file_button(cx, "open-keymap-file-error"))
}

fn render_shortcut_filter(
    filter: &gpui::Entity<InputState>,
    conflict_count: usize,
    conflicts_only: bool,
    cx: &mut Context<ShortcutsView>,
) -> impl IntoElement {
    let filter = filter.clone();
    div()
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .child(Input::new(&filter).w_full())
        .when(conflict_count > 0, |row| {
            let noun = if conflict_count == 1 {
                "conflict"
            } else {
                "conflicts"
            };
            let button = Button::new("filter-conflicts").label(format!("{conflict_count} {noun}"));
            let button = if conflicts_only {
                button.primary()
            } else {
                button.ghost()
            };
            row.child(button.on_click(cx.listener(|this, _, _, cx| {
                this.conflicts_only = !this.conflicts_only;
                cx.notify();
            })))
        })
}

fn render_no_shortcut_matches(
    filter: &gpui::Entity<InputState>,
    theme: &Theme,
    cx: &mut Context<ShortcutsView>,
) -> impl IntoElement {
    let query = filter.read(cx).value();
    let filter = filter.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_color(theme.text_muted)
                .child(format!("No shortcuts match \"{query}\".")),
        )
        .child(
            Button::new("clear-shortcut-filter")
                .label("Clear filter")
                .ghost()
                .on_click(cx.listener(move |_, _, window, cx| {
                    filter.update(cx, |input, cx| input.set_value("", window, cx));
                })),
        )
}

fn render_restore_defaults(cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    Button::new("restore-default-shortcuts")
        .label("Restore defaults")
        .ghost()
        .on_click(cx.listener(move |this, _, _, cx| {
            let previous = cx.global::<KeymapState>().clone();
            let result = cx.global_mut::<KeymapState>().restore_defaults();
            if result.is_ok() {
                this.undo_state = Some(previous);
                this.undo_action = None;
            }
            this.set_save_error(ActionId::OpenCommandPalette, result);
            cx.notify();
        }))
}

fn render_undo_shortcut_change(cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    Button::new("undo-shortcut-change")
        .label("Undo")
        .ghost()
        .on_click(cx.listener(|this, _, _, cx| this.undo_shortcut_change(cx)))
}

fn render_shortcut_notice(id: ActionId, text: String, theme: &Theme) -> impl IntoElement {
    div()
        .text_color(theme.text)
        .child(text)
        .id(format!("shortcut-notice-{}", binding_label(id)))
}

fn binding_label(id: ActionId) -> &'static str {
    id.key()
}

fn render_group(title: &str, rows: Vec<gpui::AnyElement>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(title.to_owned()),
        )
        .child(div().border_1().border_color(theme.border).children(rows))
}

struct ShortcutRow<'a> {
    binding: &'static ActionBinding,
    display: String,
    keystroke: Option<Keystroke>,
    conflict: Option<(ActionId, ActionId)>,
    edit: Option<ShortcutEdit>,
    selected: bool,
    undo: bool,
    notice: Option<&'a str>,
    separator_before: bool,
}

fn render_row(
    row: ShortcutRow<'_>,
    state: &KeymapState,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
    focus: &ConflictFocus<'_>,
) -> impl IntoElement {
    let ShortcutRow {
        binding,
        display,
        keystroke,
        conflict,
        edit,
        selected,
        undo,
        notice,
        separator_before,
    } = row;
    let id = binding.id;
    let customized = state.is_customized(id);
    let pending_conflict = match &edit {
        Some(ShortcutEdit::Conflict { conflict, .. }) => Some(*conflict),
        _ => None,
    };
    let row = theme.list_row(
        div()
            .id(format!("shortcut-row-{}", binding.id.key()))
            .min_h(px(SHORTCUT_ROW_HEIGHT))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .flex()
            .items_center()
            .gap(px(spacing::SM))
            .border_color(theme.border)
            .when(separator_before, gpui::Styled::border_t_1)
            .when(selected, |style| style.bg(theme.selected))
            .on_click({
                let weak = (*weak).clone();
                move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.start_recording(id, window, cx));
                }
            }),
        selected,
    );
    let row = if let Some((first, second)) = conflict {
        let other = if id == first { second } else { first };
        let other_label = keymap::binding(other).map_or("Unknown action", |binding| binding.label);
        let tooltip = format!("Also bound to {other_label}");
        row.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
    } else {
        row
    };
    let left = render_row_description(binding, id, conflict, pending_conflict, notice, theme);
    let result = row.child(left);
    let action_row = ShortcutRow {
        binding,
        display,
        keystroke,
        conflict,
        edit,
        selected,
        undo,
        notice,
        separator_before,
    };
    render_row_actions(result, &action_row, customized, theme, weak, focus)
}

fn render_row_description(
    binding: &'static ActionBinding,
    id: ActionId,
    conflict: Option<(ActionId, ActionId)>,
    pending_conflict: Option<ActionId>,
    notice: Option<&str>,
    theme: &Theme,
) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(div().text_size(px(BODY_SIZE)).child(binding.label))
        .when(binding.context != "Anywhere", |this| {
            this.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(binding.context),
            )
        })
        .when_some(conflict, |this, (first, second)| {
            this.child(render_conflict_detail(id, first, second, theme))
        })
        .when_some(pending_conflict, |this, conflict| {
            let other = keymap::binding(conflict).map_or("Unknown action", |item| item.label);
            this.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(format!("Used by {other}")),
            )
            .child(render_conflict_hint(theme))
        })
        .when_some(notice, |this, notice| {
            this.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(notice.to_owned()),
            )
        })
}

fn render_conflict_hint(theme: &Theme) -> gpui::Div {
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child("Enter to swap, Esc to cancel")
}

struct ConflictFocus<'a> {
    window: &'a Window,
    swap: &'a FocusHandle,
    cancel: &'a FocusHandle,
    chip: Option<&'a FocusHandle>,
}

fn render_row_actions(
    mut result: gpui::Stateful<gpui::Div>,
    row: &ShortcutRow<'_>,
    customized: bool,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
    focus: &ConflictFocus<'_>,
) -> gpui::Stateful<gpui::Div> {
    let id = row.binding.id;
    let recording = matches!(row.edit.as_ref(), Some(ShortcutEdit::Recording(_)));
    let pending_conflict = match &row.edit {
        Some(ShortcutEdit::Conflict { conflict, .. }) => Some(*conflict),
        _ => None,
    };
    if customized && row.edit.is_none() {
        let weak = (*weak).clone();
        result = result.child(
            div()
                .debug_selector(|| format!("shortcut-reset-{}", id.key()))
                .child(
                    Button::new(format!("shortcut-reset-{}", id.key()))
                        .label("Reset")
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.reset(id, cx));
                            cx.stop_propagation();
                        }),
                ),
        );
    }
    result = result.child(render_shortcut_chip(
        row.binding,
        &row.display,
        row.keystroke.as_ref(),
        recording,
        theme,
        weak,
        focus,
    ));
    if pending_conflict.is_some() {
        let weak_swap = (*weak).clone();
        let swap = Button::new(format!("shortcut-conflict-swap-{}", id.key()))
            .label("Swap")
            .primary()
            .tab_stop(false)
            .on_click(move |_, _, cx| {
                let _ = weak_swap.update(cx, ShortcutsView::swap_conflict);
                cx.stop_propagation();
            });
        result = result.child(
            div()
                .debug_selector(|| format!("shortcut-conflict-swap-{}", id.key()))
                .child(crate::theme::focus_ring(
                    swap,
                    focus.swap,
                    focus.window,
                    theme,
                )),
        );
        let weak_cancel = (*weak).clone();
        let cancel = Button::new(format!("shortcut-conflict-cancel-{}", id.key()))
            .label("Cancel")
            .ghost()
            .tab_stop(false)
            .on_click(move |_, _, cx| {
                let _ = weak_cancel.update(cx, ShortcutsView::cancel_edit);
                cx.stop_propagation();
            });
        result = result.child(
            div()
                .debug_selector(|| format!("shortcut-conflict-cancel-{}", id.key()))
                .child(crate::theme::focus_ring(
                    cancel,
                    focus.cancel,
                    focus.window,
                    theme,
                )),
        );
    }
    if row.undo && row.edit.is_none() {
        let weak = (*weak).clone();
        result = result.child(
            div()
                .debug_selector(|| format!("shortcut-undo-{}", id.key()))
                .child(
                    Button::new(format!("shortcut-undo-{}", id.key()))
                        .label("Undo")
                        .ghost()
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, ShortcutsView::undo_shortcut_change);
                            cx.stop_propagation();
                        }),
                ),
        );
    }
    if row.conflict.is_some() {
        result = result.child(div().text_color(theme.status_error).child("Conflict"));
    }
    result
}

fn render_conflict_detail(
    id: ActionId,
    first: ActionId,
    second: ActionId,
    theme: &Theme,
) -> gpui::Div {
    let winner = keymap::binding(first).map_or("Unknown action", |binding| binding.label);
    let other = if id == first { second } else { first };
    let other_label = keymap::binding(other).map_or("Unknown action", |binding| binding.label);
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.status_error)
        .child(format!("Conflict with {other_label}. {winner} wins."))
}

fn render_shortcut_chip(
    binding: &ActionBinding,
    display: &str,
    keystroke: Option<&Keystroke>,
    recording: bool,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
    focus: &ConflictFocus<'_>,
) -> impl IntoElement {
    let id = binding.id;
    let label = recording.then_some("Type shortcut");
    let click = {
        let weak = (*weak).clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |this, cx| this.start_recording(id, window, cx));
        }
    };
    let button = Button::new(format!("shortcut-chip-{}", binding.id.key()))
        .tab_stop(focus.chip.is_none())
        .min_w(px(CONTROL_HEIGHT_SM))
        .when_some(label, Button::label)
        .when_some(keystroke.filter(|_| !recording), |button, stroke| {
            button.child(Kbd::new(stroke.clone()))
        })
        .when(keystroke.is_none() && !recording, |button| {
            button.label(display.to_owned())
        })
        .accessibility_label(if recording {
            format!("Recording shortcut for {}", binding.label)
        } else if let Some(stroke) = keystroke.as_ref() {
            format!(
                "Change shortcut for {}: {}",
                binding.label,
                spoken_keystroke_label(stroke)
            )
        } else {
            format!("Change shortcut for {}: {display}", binding.label)
        })
        .tooltip(format!("Change shortcut for {}", binding.label));
    let button = if recording {
        button.primary().on_click(click)
    } else {
        button.ghost().on_click(click)
    };
    let button = if let Some(chip_focus) = focus.chip {
        crate::theme::focus_ring(button, chip_focus, focus.window, theme).into_any_element()
    } else {
        button.into_any_element()
    };
    div()
        .debug_selector(|| format!("shortcut-chip-{}", binding.id.key()))
        .flex()
        .flex_col()
        .items_end()
        .gap(px(spacing::XXXS))
        .child(button)
        .when(recording, |column| {
            column.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Press Escape to cancel. Backspace or Delete clears."),
            )
        })
}

fn spoken_keystroke_label(stroke: &Keystroke) -> String {
    let modifiers = stroke.modifiers;
    let mut parts = Vec::with_capacity(6);
    if modifiers.control {
        parts.push("Control".to_owned());
    }
    if modifiers.alt {
        parts.push(if cfg!(target_os = "macos") {
            "Option".to_owned()
        } else {
            "Alt".to_owned()
        });
    }
    if modifiers.shift {
        parts.push("Shift".to_owned());
    }
    if modifiers.platform {
        parts.push(if cfg!(target_os = "macos") {
            "Command".to_owned()
        } else if cfg!(target_os = "windows") {
            "Windows".to_owned()
        } else {
            "Super".to_owned()
        });
    }
    if modifiers.function {
        parts.push("Fn".to_owned());
    }

    let key = match stroke.key.as_str() {
        "backspace" | "delete" => "Delete".to_owned(),
        "enter" => "Return".to_owned(),
        "escape" => "Escape".to_owned(),
        "space" => "Space".to_owned(),
        "tab" => "Tab".to_owned(),
        "left" => "Left Arrow".to_owned(),
        "right" => "Right Arrow".to_owned(),
        "up" => "Up Arrow".to_owned(),
        "down" => "Down Arrow".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        key if key.len() == 1 => key.to_uppercase(),
        key => {
            let mut chars = key.chars();
            chars.next().map_or_else(
                || key.to_owned(),
                |first| format!("{}{}", first.to_uppercase(), chars.as_str()),
            )
        }
    };
    parts.push(key);
    parts.join(" ")
}

#[cfg(test)]
mod accessibility_tests {
    use super::*;

    #[test]
    fn interleaved_shortcut_bindings_share_one_ordered_section() {
        let sections = ordered_shortcut_sections();
        let section_names = sections
            .iter()
            .map(|(section, _)| *section)
            .collect::<Vec<_>>();
        assert_eq!(
            section_names,
            vec![
                "General",
                "Work",
                "Composer",
                "Seat",
                "Inbox",
                "Navigation",
                "Chat"
            ]
        );

        let work = sections
            .iter()
            .find(|(section, _)| *section == "Work")
            .expect("Work section exists");
        assert_eq!(
            work.1.iter().map(|binding| binding.id).collect::<Vec<_>>(),
            vec![
                ActionId::NewWork,
                ActionId::StartWork,
                ActionId::ScheduleWork
            ]
        );
    }

    #[test]
    fn shortcut_accessibility_label_spells_modifier_glyphs_as_words() {
        let stroke = Keystroke::parse("cmd-alt-shift-enter").expect("valid shortcut");
        let spoken = spoken_keystroke_label(&stroke);

        if cfg!(target_os = "macos") {
            assert_eq!(spoken, "Option Shift Command Return");
        } else if cfg!(target_os = "windows") {
            assert_eq!(spoken, "Alt Shift Windows Return");
        } else {
            assert_eq!(spoken, "Alt Shift Super Return");
        }
    }
}
