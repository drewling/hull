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

use crate::components::{page_title, settings_section, settings_section_heading};
use crate::theme::ActiveHullTheme as _;
use crate::{
    keymap::{self, ActionBinding, ActionId, KeymapState},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT_SM, META_SIZE, SHORTCUT_ROW_HEIGHT,
        spacing,
    },
};
use std::collections::HashMap;

mod navigation;
mod providers;

pub(crate) enum SettingsEvent {
    RetryRuntime,
    ProviderChanged,
    ReturnToContext,
}

impl gpui::EventEmitter<SettingsEvent> for SettingsView {}

pub(crate) struct SettingsView {
    filter: gpui::Entity<InputState>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    chip_focus: HashMap<ActionId, FocusHandle>,
    _focus_out: Subscription,
    recording: Option<ActionId>,
    selected: Option<ActionId>,
    notice: Option<(ActionId, String)>,
    provider_profiles: providers::ProviderProfiles,
    window_handle: gpui::AnyWindowHandle,
    runtime_starting: bool,
    learned: Option<gpui::Entity<crate::user_model_view::UserModelView>>,
    scroll: gpui::ScrollHandle,
    learned_anchor: gpui::ScrollAnchor,
}

impl SettingsView {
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
        let focus_out = cx.on_focus_out(&focus, window, |this, _, _, cx| {
            if this.recording.take().is_some() {
                cx.notify();
            }
        });
        let scroll = gpui::ScrollHandle::new();
        let learned_anchor = gpui::ScrollAnchor::for_handle(scroll.clone());
        Self {
            filter,
            focus,
            list_focus: cx.focus_handle().tab_stop(true),
            chip_focus,
            _focus_out: focus_out,
            recording: None,
            selected: None,
            notice: None,
            provider_profiles: providers::ProviderProfiles::default(),
            window_handle,
            runtime_starting: false,
            learned: None,
            scroll,
            learned_anchor,
        }
    }

    pub(crate) fn set_runtime_state(
        &mut self,
        data: Option<crate::runtime_data::RuntimeHostData>,
        runtime_starting: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime_starting = runtime_starting;
        self.provider_profiles.set_data(data.clone(), cx);
        match (data, &self.learned) {
            (Some(data), Some(view)) => view.update(cx, |view, cx| view.set_data(data, cx)),
            (Some(data), None) => {
                self.learned =
                    Some(cx.new(|cx| crate::user_model_view::UserModelView::new(data, cx)));
            }
            (None, _) => self.learned = None,
        }
        cx.notify();
    }

    pub(crate) fn show_learned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            this.learned_anchor.scroll_to(window, cx);
            if let Some(view) = &this.learned {
                view.update(cx, |view, cx| view.focus_scope(window, cx));
            }
        });
    }

    pub(super) fn retry_runtime(&mut self, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::RetryRuntime);
    }

    fn start_recording(&mut self, id: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(id);
        self.selected = Some(id);
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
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
        if let Some(recording) = self.recording {
            self.record_shortcut_key(recording, event, window, cx);
            cx.stop_propagation();
            return;
        }
        let learned_focused = self
            .learned
            .as_ref()
            .is_some_and(|view| view.read(cx).contains_focus(window, cx));
        if learned_focused {
            if event.keystroke.key.eq_ignore_ascii_case("tab") {
                let handled = self.learned.as_ref().is_some_and(|view| {
                    view.update(cx, |view, cx| {
                        view.move_evidence_focus(event.keystroke.modifiers.shift, window, cx)
                    })
                });
                if !handled {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                }
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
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
    fn set_shortcut(&mut self, id: ActionId, chord: Option<String>, cx: &mut Context<Self>) {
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
        self.notice = result.err().map(|error| (id, error));
        self.recording = None;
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
        let focus_target = navigation::keyboard_action_target(
            self.selected,
            &visible,
            self.list_focus.is_focused(window),
        );
        if let Some(selected) = navigation::select_visible_action(self.selected, &visible, &key) {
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

    fn reset(&mut self, id: ActionId, cx: &mut Context<Self>) {
        let result = cx.global_mut::<KeymapState>().reset(id);
        self.set_save_error(id, result);
        cx.notify();
    }

    fn reveal_keymap_file(&mut self, cx: &mut Context<Self>) {
        let path = cx.global::<KeymapState>().file_path.clone();
        self.notice = crate::platform::reveal_file_in_file_manager(&path)
            .err()
            .map(|error| {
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
                query.is_empty() || normalize_query(&searchable).contains(&query)
            })
            .map(|binding| binding.id)
            .collect()
    }
}

fn normalize_query(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .replace("command", "cmd")
        .replace([' ', '+', '-'], "")
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let keymap = cx.try_global::<KeymapState>().cloned().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let conflicts = keymap.conflicts();
        let groups = render_shortcut_groups(self, &keymap, &weak, window, cx, &conflicts);
        let no_results = groups.is_empty();
        let trailing = keymap
            .file_error_line
            .is_none()
            .then(|| open_keymap_file_button(cx, "open-keymap-file").into_any_element());
        let shortcut_content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(Input::new(&self.filter).w_full())
            .when_some(keymap.file_error_line, |content, line| {
                content.child(render_keymap_file_error(line, cx))
            })
            .when(no_results, |content| {
                content.child(render_no_shortcut_matches(&self.filter, cx))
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
            );
        div()
            .id("settings-shortcuts-page")
            .track_focus(&self.focus)
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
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
                    .child(page_title("Settings").text_color(theme.text))
                    .child(self.provider_profiles.render(self.runtime_starting, cx))
                    .child(
                        settings_section(
                            "What Hull has learned",
                            "A global profile learned from your answers and overrides.",
                            None,
                            self.learned.as_ref().map_or_else(
                                || {
                                    div()
                                        .child(if self.runtime_starting {
                                            "Loading profile…"
                                        } else {
                                            "Connect Hull to see what it has learned."
                                        })
                                        .into_any_element()
                                },
                                |view| view.clone().into_any_element(),
                            ),
                            cx,
                        )
                        .id("settings-learned-section")
                        .anchor_scroll(Some(self.learned_anchor.clone())),
                    )
                    .child(settings_section(
                        "Shortcuts",
                        "Select a shortcut, then press the new keys.",
                        trailing,
                        shortcut_content,
                        cx,
                    ))
                    .child(render_voice_section(cx))
                    .when(keymap.customized(), |page| {
                        page.child(render_restore_defaults(cx))
                    })
                    .when_some(self.notice.clone(), |page, (id, text)| {
                        page.child(render_shortcut_notice(id, text, cx))
                    }),
            )
    }
}

fn render_voice_preference(cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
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
                            // The view or window may already be closed.
                            weak.update(cx, |view, cx| {
                                let result = cx
                                    .global_mut::<crate::voice_preferences::VoicePreferences>()
                                    .set_hold_to_talk(*checked);
                                view.notice = result.err().map(|error| {
                                    (ActionId::Dictate, format!("Could not save Hold to talk: {error}"))
                                });
                                cx.notify();
                            }).ok();
                        }),
                ),
            false,
        )
}

fn render_shortcut_groups(
    view: &SettingsView,
    keymap: &KeymapState,
    weak: &gpui::WeakEntity<SettingsView>,
    window: &Window,
    cx: &Context<SettingsView>,
    conflicts: &[(ActionId, ActionId)],
) -> Vec<gpui::Div> {
    let query = normalize_query(&view.filter.read(cx).value());
    let list_focused = view.list_focus.is_focused(window);
    let focus_target = if list_focused {
        navigation::keyboard_action_target(view.selected, &view.visible_actions(cx), list_focused)
    } else {
        None
    };
    let mut groups = Vec::new();
    for (section, bindings) in ordered_shortcut_sections() {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for binding in bindings {
            let display = keymap::display_state_chord(binding.id, keymap)
                .unwrap_or_else(|| "Add shortcut".to_owned());
            let keystroke = keymap
                .chord(binding.id)
                .and_then(|chord| Keystroke::parse(chord).ok());
            let matching_conflict = conflicts
                .iter()
                .find(|(first, second)| *first == binding.id || *second == binding.id)
                .copied();
            let raw = keymap
                .chord(binding.id)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let search = normalize_query(&format!(
                "{} {} {}",
                binding.label.to_lowercase(),
                display.to_lowercase(),
                raw.replace("secondary", "cmd")
            ));
            if !query.is_empty() && !search.contains(&query) {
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
                        recording: view.recording == Some(binding.id),
                        selected: view.selected == Some(binding.id),
                        keyboard_focus: focus_target,
                        notice: view
                            .notice
                            .as_ref()
                            .filter(|(notice_id, _)| *notice_id == binding.id)
                            .map(|(_, notice)| notice.as_str()),
                        separator_before,
                    },
                    keymap,
                    weak,
                    &ChipFocus {
                        window,
                        chip: view.chip_focus.get(&binding.id),
                    },
                    cx,
                )
                .into_any_element(),
            );
        }
        if !rows.is_empty() {
            groups.push(render_group(section, rows, cx));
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
fn open_keymap_file_button(cx: &mut Context<SettingsView>, id: &'static str) -> impl IntoElement {
    Button::new(id)
        .label("Open keymap file")
        .small()
        .outline()
        .flex_shrink_0()
        .on_click(cx.listener(|this, _, _, cx| this.reveal_keymap_file(cx)))
}

fn render_voice_section(cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .pt(px(spacing::SM))
        .border_t_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(settings_section_heading("Voice", None, cx))
        .child(render_voice_preference(cx))
}

fn render_keymap_file_error(line: usize, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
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

fn render_no_shortcut_matches(
    filter: &gpui::Entity<InputState>,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let query = filter.read(cx).value();
    let filter = filter.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_color(theme.text_muted)
                .child(format!("No shortcuts match “{query}”.")),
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

fn render_restore_defaults(cx: &mut Context<SettingsView>) -> impl IntoElement {
    Button::new("restore-default-shortcuts")
        .label("Restore defaults")
        .ghost()
        .on_click(cx.listener(move |this, _, _, cx| {
            let result = cx.global_mut::<KeymapState>().restore_defaults();
            this.set_save_error(ActionId::OpenCommandPalette, result);
            cx.notify();
        }))
}

fn render_shortcut_notice(id: ActionId, text: String, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .text_color(theme.text)
        .child(text)
        .id(format!("shortcut-notice-{}", id.key()))
}

fn render_group(title: &str, rows: Vec<gpui::AnyElement>, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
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
    recording: bool,
    selected: bool,
    keyboard_focus: Option<ActionId>,
    notice: Option<&'a str>,
    separator_before: bool,
}

fn render_row(
    row: ShortcutRow<'_>,
    state: &KeymapState,
    weak: &gpui::WeakEntity<SettingsView>,
    focus: &ChipFocus<'_>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let ShortcutRow {
        binding,
        display,
        keystroke,
        conflict,
        recording,
        selected,
        keyboard_focus,
        notice,
        separator_before,
    } = row;
    let id = binding.id;
    let customized = state.is_customized(id);
    let mut row = theme.list_row(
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
                    // The view or window may already be closed.
                    weak.update(cx, |this, cx| this.start_recording(id, window, cx))
                        .ok();
                }
            }),
        selected,
    );
    if keyboard_focus == Some(id) {
        row = row.shadow(vec![crate::hull_row::keyboard_focus_ring(cx)]);
    }
    let row = if let Some((first, second)) = conflict {
        let other = if id == first { second } else { first };
        let other_label = keymap::binding(other).map_or("Unknown action", |binding| binding.label);
        let tooltip = format!("Also bound to {other_label}");
        row.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
    } else {
        row
    };
    let mut result = row.child(render_row_description(binding, id, conflict, notice, cx));
    if customized && !recording {
        let weak = (*weak).clone();
        result = result.child(
            div()
                .debug_selector(|| format!("shortcut-reset-{}", id.key()))
                .child(
                    Button::new(format!("shortcut-reset-{}", id.key()))
                        .label("Reset")
                        .outline()
                        .small()
                        .on_click(move |_, _, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, |this, cx| this.reset(id, cx)).ok();
                            cx.stop_propagation();
                        }),
                ),
        );
    }
    result = result.child(render_shortcut_chip(
        binding,
        &display,
        keystroke.as_ref(),
        recording,
        weak,
        focus,
        cx,
    ));
    if conflict.is_some() {
        result = result.child(div().text_color(theme.status_error).child("Conflict"));
    }
    result
}

fn render_row_description(
    binding: &'static ActionBinding,
    id: ActionId,
    conflict: Option<(ActionId, ActionId)>,
    notice: Option<&str>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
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
            this.child(render_conflict_detail(id, first, second, cx))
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

struct ChipFocus<'a> {
    window: &'a Window,
    chip: Option<&'a FocusHandle>,
}

fn render_conflict_detail(
    id: ActionId,
    first: ActionId,
    second: ActionId,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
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
    weak: &gpui::WeakEntity<SettingsView>,
    focus: &ChipFocus<'_>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let id = binding.id;
    let label = recording.then_some("Type shortcut");
    let click = {
        let weak = (*weak).clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            // The view or window may already be closed.
            weak.update(cx, |this, cx| this.start_recording(id, window, cx))
                .ok();
        }
    };
    let button = Button::new(format!("shortcut-chip-{}", binding.id.key()))
        .tab_stop(focus.chip.is_none())
        .min_w(px(CONTROL_HEIGHT_SM))
        .when_some(label, Button::label)
        .when_some(keystroke.filter(|_| !recording), |button, stroke| {
            button.child(
                Kbd::new(stroke.clone())
                    .outline()
                    .text_color(theme.text)
                    .text_size(px(META_SIZE)),
            )
        })
        .when(keystroke.is_none() && !recording, |button| {
            button.label(display.to_owned())
        })
        .accessibility_label(if recording {
            format!("Recording shortcut for {}", binding.label)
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
        crate::theme::focus_ring(button, chip_focus, focus.window, cx).into_any_element()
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

#[cfg(test)]
mod accessibility_tests {
    use super::*;

    #[gpui::test]
    async fn learned_confirmation_keeps_keyboard_focus_inside_settings(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (_root, store, _runtime, _executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        let answer = crate::runtime_data::test_support::create_routed_question(&data, &store);
        store.answer_decision(answer).unwrap();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut settings = SettingsView::new(window, cx);
            settings.set_runtime_state(Some(data.host_data()), false, cx);
            settings.show_learned(window, cx);
            settings
        });
        let controls = crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Forget")),
        )
        .await;
        let forget = controls
            .iter()
            .find(|item| item.label() == Some("Forget"))
            .unwrap()
            .bounds();
        window.simulate_click(forget.center(), gpui::Modifiers::default());
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("tab");
        window.simulate_keystrokes("enter");
        let controls = crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Forget")),
        )
        .await;
        let forget = controls
            .iter()
            .find(|item| item.label() == Some("Forget"))
            .unwrap()
            .bounds();
        window.simulate_click(forget.center(), gpui::Modifiers::default());
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("escape");
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Forget")),
        )
        .await;
        assert_eq!(store.user_profile().unwrap().evidence.len(), 1);
        window.update(|_, cx| assert!(!settings.read(cx).is_recording()));
    }

    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Checks forward and reverse focus across the complete Learned section."
    )]
    async fn learned_tab_order_reaches_actions_and_returns_to_switch(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (_root, store, _runtime, _executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        let answer = crate::runtime_data::test_support::create_routed_question(&data, &store);
        store.answer_decision(answer).unwrap();
        let (_settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view.show_learned(window, cx);
            view
        });
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Forget")),
        )
        .await;
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        let assert_focus =
            |window: &mut gpui::VisualTestContext, label: &str| {
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    assert!(gpui_kit::base::test_support::snapshots(window).iter()
                    .any(|item| item.label() == Some(label) && item.focused() == Some(true)),
                    "expected focus on {label}");
                });
            };
        window.simulate_keystrokes("tab");
        assert_focus(window, "Learn from answers and overrides");
        window.simulate_keystrokes("tab");
        assert_focus(window, "Update now");
        window.simulate_keystrokes("tab space");
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| item.label() == Some("Confirm"))
                    && items.iter().any(|item| item.label() == Some("Forget"))
            },
        )
        .await;
        window.simulate_keystrokes("escape");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("tab space");
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| item.label() == Some("Confirm"))
                    && !items.iter().any(|item| item.label() == Some("Forget"))
            },
        )
        .await;
        window.simulate_keystrokes("escape");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("shift-tab shift-tab");
        assert_focus(window, "Update now");
        window.simulate_keystrokes("shift-tab");
        assert_focus(window, "Learn from answers and overrides");
        assert_eq!(store.user_profile().unwrap().evidence.len(), 1);
    }

    #[test]
    fn shortcut_filter_matches_space_separated_command_keys() {
        let shortcut = normalize_query("cmd-k");
        let query = normalize_query("cmd k");
        assert!(shortcut.contains(&query));
    }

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
                "Inbox",
                "Navigation",
                "Chat",
                "Project Home"
            ]
        );

        let work = sections
            .iter()
            .find(|(section, _)| *section == "Work")
            .expect("Work section exists");
        assert_eq!(
            work.1.iter().map(|binding| binding.id).collect::<Vec<_>>(),
            vec![ActionId::NewWork]
        );

        let project_home = sections
            .iter()
            .find(|(section, _)| *section == "Project Home")
            .expect("Project Home section exists");
        assert_eq!(
            project_home
                .1
                .iter()
                .map(|binding| binding.id)
                .collect::<Vec<_>>(),
            vec![
                ActionId::NextProjectHomeRow,
                ActionId::PreviousProjectHomeRow,
                ActionId::OpenProjectHomeRow
            ]
        );
    }
}
