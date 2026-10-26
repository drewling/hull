use gpui::{
    Context, FocusHandle, Focusable, InteractiveElement, Keystroke, Render, Window, div,
    prelude::*, px,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};

use crate::{
    keymap::{self, ActionBinding, ActionId, KeymapState},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, LABEL_SIZE, META_SIZE, PAGE_TITLE_SIZE,
        SHORTCUT_ROW_HEIGHT, Theme, spacing,
    },
};
use std::process::Command;

pub(crate) struct ShortcutsView {
    filter: gpui::Entity<InputState>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    recording: Option<ActionId>,
    selected: Option<ActionId>,
    conflicts_only: bool,
    notice: Option<(ActionId, String)>,
    undo_state: Option<KeymapState>,
}

impl ShortcutsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by action or key"));
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            filter,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            recording: None,
            selected: None,
            conflicts_only: false,
            notice: None,
            undo_state: None,
        }
    }

    fn start_recording(&mut self, id: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(id);
        self.selected = Some(id);
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window_focus_filter(&self.filter, window, cx);
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub(crate) fn intercept_recording_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.is_some() {
            self.key_down(event, window, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn notice_text(&self) -> Option<&str> {
        self.notice.as_ref().map(|(_, text)| text.as_str())
    }

    pub(crate) fn filter_has_focus(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(recording) = self.recording {
            self.record_shortcut_key(recording, event, cx);
            cx.stop_propagation();
            return;
        }
        self.navigate_shortcuts_key(event, window, cx);
    }

    fn record_shortcut_key(
        &mut self,
        recording: ActionId,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.recording = None;
            cx.notify();
            return;
        }
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "shift" | "control" | "alt" | "cmd" | "meta"
        ) {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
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
        self.undo_state = Some(cx.global::<KeymapState>().clone());
        match cx.global_mut::<KeymapState>().set(recording, Some(chord)) {
            Ok(()) => {
                self.recording = None;
                self.notice = None;
            }
            Err(conflict) => {
                self.undo_state = None;
                let message = if conflict == "That key combination cannot be used" {
                    conflict
                } else {
                    format!(
                        "{} is already used by {conflict}.",
                        display_chord(&event.keystroke)
                    )
                };
                self.notice = Some((recording, message));
                self.recording = None;
            }
        }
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
        if matches!(key.as_str(), "up" | "down" | "home" | "end") && !visible.is_empty() {
            let current = self
                .selected
                .and_then(|id| visible.iter().position(|item| *item == id));
            let index = match key.as_str() {
                "home" => 0,
                "end" => visible.len() - 1,
                "up" => current.map_or(visible.len() - 1, |index| index.saturating_sub(1)),
                _ => current.map_or(0, |index| (index + 1).min(visible.len() - 1)),
            };
            self.selected = Some(visible[index]);
            cx.notify();
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "enter" | "space")
            && let Some(id) = self.selected.or_else(|| visible.first().copied())
        {
            self.start_recording(id, window, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if matches!(key.as_str(), "backspace" | "delete")
            && let Some(id) = self.selected
        {
            self.undo_state = Some(cx.global::<KeymapState>().clone());
            let result = cx.global_mut::<KeymapState>().set(id, None);
            self.notice = result
                .err()
                .map(|error| (id, format!("Could not save keymap: {error}")));
            cx.notify();
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if event.keystroke.modifiers.platform && event.keystroke.key.eq_ignore_ascii_case("f") {
            window_focus_filter(&self.filter, window, cx);
            cx.stop_propagation();
        }
    }

    fn reset(&mut self, id: ActionId, cx: &mut Context<Self>) {
        self.undo_state = Some(cx.global::<KeymapState>().clone());
        let result = cx.global_mut::<KeymapState>().reset(id);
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
        let groups = render_shortcut_groups(self, &keymap, &theme, &weak, cx, &conflicts);
        let no_results = groups.is_empty();
        let recording = self.recording;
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
                    .child(render_shortcut_header(
                        keymap.file_error_line.is_none(),
                        &theme,
                        cx,
                    ))
                    .when_some(keymap.file_error_line, |page, line| {
                        page.child(render_keymap_file_error(line, &theme, cx))
                    })
                    .child(render_shortcut_filter(
                        &self.filter,
                        conflict_count,
                        self.conflicts_only,
                        cx,
                    ))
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
                            .gap(px(spacing::MD))
                            .children(groups),
                    )
                    .when(recording.is_some(), |page| {
                        page.child(render_recording_hint(&theme))
                    })
                    .when(keymap.customized(), |page| {
                        page.child(render_restore_defaults(cx))
                    })
                    .when(self.undo_state.is_some(), |page| {
                        page.child(render_undo_shortcut_change(cx))
                    })
                    .when_some(self.notice.clone(), |page, (id, text)| {
                        page.child(render_shortcut_notice(id, text, &theme))
                    }),
            )
    }
}

fn render_shortcut_groups(
    view: &ShortcutsView,
    keymap: &KeymapState,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
    cx: &Context<ShortcutsView>,
    conflicts: &[(ActionId, ActionId)],
) -> Vec<gpui::Div> {
    let query = normalize_query(&view.filter.read(cx).value());
    let mut groups = Vec::new();
    let mut current_section = "";
    let mut rows: Vec<gpui::AnyElement> = Vec::new();
    for binding in keymap::ACTION_BINDINGS {
        if binding.section != current_section {
            if !rows.is_empty() {
                groups.push(render_group(
                    current_section,
                    std::mem::take(&mut rows),
                    theme,
                ));
            }
            current_section = binding.section;
        }
        let display = keymap::display_state_chord(binding.id, keymap)
            .unwrap_or_else(|| "Add shortcut".to_owned());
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
        if (!query.is_empty() && !search.contains(&query))
            || (view.conflicts_only && matching_conflict.is_none())
        {
            continue;
        }
        rows.push(
            render_row(
                ShortcutRow {
                    binding,
                    display,
                    conflict: matching_conflict,
                    recording: view.recording == Some(binding.id),
                    selected: view.selected == Some(binding.id),
                    notice: view
                        .notice
                        .as_ref()
                        .filter(|(notice_id, _)| *notice_id == binding.id)
                        .map(|(_, notice)| notice.as_str()),
                },
                keymap,
                theme,
                weak,
            )
            .into_any_element(),
        );
    }
    if !rows.is_empty() {
        groups.push(render_group(current_section, rows, theme));
    }
    groups
}

/// `show_open_file` is false while the keymap file is malformed, because the
/// error banner below already offers the same action next to the problem.
fn render_shortcut_header(
    show_open_file: bool,
    theme: &Theme,
    cx: &mut Context<ShortcutsView>,
) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(spacing::MD))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child(
                    div()
                        .text_size(px(PAGE_TITLE_SIZE))
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("Shortcuts"),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Click a shortcut, then press the new keys."),
                ),
        )
        .when(show_open_file, |header| {
            header.child(
                Button::new("open-keymap-file")
                    .label("Open keymap file")
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.reveal_keymap_file(cx))),
            )
        })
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
        .child(
            Button::new("open-keymap-file-error")
                .label("Open keymap file")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.reveal_keymap_file(cx))),
        )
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

fn render_recording_hint(theme: &Theme) -> impl IntoElement {
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child("Press Escape to cancel.")
}

fn render_restore_defaults(cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    Button::new("restore-default-shortcuts")
        .label("Restore defaults")
        .ghost()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.undo_state = Some(cx.global::<KeymapState>().clone());
            let result = cx.global_mut::<KeymapState>().restore_defaults();
            this.set_save_error(ActionId::OpenCommandPalette, result);
            cx.notify();
        }))
}

fn render_undo_shortcut_change(cx: &mut Context<ShortcutsView>) -> impl IntoElement {
    Button::new("undo-shortcut-change")
        .label("Undo")
        .ghost()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(previous) = this.undo_state.take() {
                let result = cx.global_mut::<KeymapState>().restore_from(&previous);
                this.set_save_error(ActionId::OpenCommandPalette, result);
            }
            cx.notify();
        }))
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
        .gap(px(spacing::MD))
        .child(
            div()
                .text_size(px(LABEL_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_owned()),
        )
        .child(div().border_1().border_color(theme.border).children(rows))
}

struct ShortcutRow<'a> {
    binding: &'static ActionBinding,
    display: String,
    conflict: Option<(ActionId, ActionId)>,
    recording: bool,
    selected: bool,
    notice: Option<&'a str>,
}

fn render_row(
    row: ShortcutRow<'_>,
    state: &KeymapState,
    theme: &Theme,
    weak: &gpui::WeakEntity<ShortcutsView>,
) -> impl IntoElement {
    let ShortcutRow {
        binding,
        display,
        conflict,
        recording,
        selected,
        notice,
    } = row;
    let id = binding.id;
    let customized = state.is_customized(id);
    let row = theme.list_row(
        div()
            .id(format!("shortcut-row-{}", binding.id.key()))
            .min_h(px(SHORTCUT_ROW_HEIGHT))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .flex()
            .items_center()
            .gap(px(spacing::SM))
            .border_b_1()
            .border_color(theme.border)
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
    let left = div()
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
        .when_some(notice, |this, notice| {
            this.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(notice.to_owned()),
            )
        });
    let mut result = row.child(left);
    if customized && !recording {
        let weak = (*weak).clone();
        result = result.child(
            Button::new(format!("shortcut-reset-{}", binding.id.key()))
                .label("Reset")
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.reset(id, cx));
                }),
        );
    }
    result = result.child(render_shortcut_chip(binding, display, recording, weak));
    if conflict.is_some() {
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
    display: String,
    recording: bool,
    weak: &gpui::WeakEntity<ShortcutsView>,
) -> impl IntoElement {
    let id = binding.id;
    let label = if recording {
        "Press keys…".to_owned()
    } else {
        display
    };
    let click = {
        let weak = (*weak).clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |this, cx| this.start_recording(id, window, cx));
        }
    };
    let button = Button::new(format!("shortcut-chip-{}", binding.id.key()))
        .label(label)
        .tooltip(format!("Change shortcut for {}", binding.label));
    if recording {
        button.primary().on_click(click)
    } else {
        button.ghost().on_click(click)
    }
}
