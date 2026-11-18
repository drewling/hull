use gpui::{Context, FocusHandle, InteractiveElement, Keystroke, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    kbd::Kbd,
    tooltip::Tooltip,
};

use crate::settings_view::SHORTCUT_ROW_HEIGHT;
use crate::theme::ActiveHullTheme as _;
use crate::{
    keymap::{self, ActionBinding, ActionId, KeymapState},
    theme::{BODY_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, SURFACE_RADIUS, spacing},
};
use gpui_kit::TestSupportExt as _;

/// The hint line every shortcut row reserves under its text (one `META_SIZE` line).
const HINT_LINE_HEIGHT: f32 = 16.0;
/// The label's line, which the row's controls are centred on.
const LABEL_LINE_HEIGHT: f32 = 20.0;

use super::{
    SettingsView,
    shortcuts_input::{normalize_query, row_matches_query},
};
use crate::components::settings_section;
use gpui::AnyElement;

impl SettingsView {
    pub(super) fn render_shortcuts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keymap = cx.try_global::<KeymapState>().cloned().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let conflicts = keymap.conflicts();
        let groups = render_shortcut_groups(self, &keymap, &weak, window, cx, &conflicts);
        let no_results = groups.is_empty();
        let trailing = keymap
            .file_error_line
            .is_none()
            .then(|| open_keymap_file_button(cx, "open-keymap-file").into_any_element());
        let content = div()
            .debug_selector(|| "settings-shortcuts-page".to_owned())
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
                    .gap(px(spacing::XL))
                    .children(groups),
            );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(settings_section(
                "Shortcuts",
                "Select a shortcut, then press the new keys.",
                trailing,
                content,
                cx,
            ))
            .when(keymap.customized(), |page| {
                page.child(render_restore_defaults(cx))
            })
            // A notice about a visible row shows in that row only; one about the page, or about a row
            // the filter hides, shows here, so a save or refusal message is never lost.
            .when_some(
                self.notice
                    .clone()
                    .filter(|(id, _)| id.is_none_or(|id| !self.visible_actions(cx).contains(&id))),
                |page, (id, text)| page.child(render_shortcut_notice(id, text, cx)),
            )
            .into_any_element()
    }
}

pub(super) fn render_shortcut_groups(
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
        super::navigation::keyboard_action_target(
            view.selected,
            &view.visible_actions(cx),
            list_focused,
        )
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
            if !query.is_empty() && !row_matches_query(binding, keymap, &query) {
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
                            .filter(|(notice_id, _)| *notice_id == Some(binding.id))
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

pub(super) fn ordered_shortcut_sections() -> Vec<(&'static str, Vec<&'static ActionBinding>)> {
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
pub(super) fn open_keymap_file_button(
    cx: &mut Context<SettingsView>,
    id: &'static str,
) -> impl IntoElement {
    Button::new(id)
        .label("Open keymap file")
        .small()
        .outline()
        .flex_shrink_0()
        .on_click(cx.listener(|this, _, _, cx| this.reveal_keymap_file(cx)))
}

pub(super) fn render_keymap_file_error(
    line: usize,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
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

pub(super) fn render_no_shortcut_matches(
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
                .id("shortcut-no-match")
                .role(gpui::Role::Label)
                .aria_label(format!("No shortcuts match “{query}”."))
                .text_color(theme.text_muted)
                .child(format!("No shortcuts match “{query}”."))
                .test_support(),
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

pub(super) fn render_restore_defaults(cx: &mut Context<SettingsView>) -> impl IntoElement {
    Button::new("restore-default-shortcuts")
        .label("Restore defaults")
        .ghost()
        .on_click(cx.listener(move |this, _, _, cx| {
            let result = cx.global_mut::<KeymapState>().restore_defaults();
            this.set_save_error(None, result);
            cx.notify();
        }))
}

pub(super) fn render_shortcut_notice(
    id: Option<ActionId>,
    text: String,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .debug_selector(|| "settings-notice".to_owned())
        .text_color(theme.text)
        .child(text)
        .id(format!(
            "shortcut-notice-{}",
            id.map_or("page", ActionId::key)
        ))
}

fn render_group(title: &str, rows: Vec<gpui::AnyElement>, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(title.to_owned()),
        )
        .child(
            div()
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(rows),
        )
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
            .items_start()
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
    // Every row reserves the hint line under its text, so starting to record fills it without moving the
    // rows below; the cost is a taller row at rest.
    let result = row.child(
        render_row_description(binding, id, conflict, notice, cx).child(
            div()
                .h(px(HINT_LINE_HEIGHT))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .when(recording, |line| {
                    line.child("Press Escape to cancel. Backspace or Delete clears.")
                }),
        ),
    );
    // The controls share the label's centre line: the hint line below the text is reserved space, so
    // centring them on the whole row would leave the label sitting above them.
    let mut controls = div()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .h(px(LABEL_LINE_HEIGHT));
    if customized && !recording {
        let weak = (*weak).clone();
        controls = controls.child(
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
    controls = controls.child(render_shortcut_chip(
        binding,
        &display,
        keystroke.as_ref(),
        recording,
        weak,
        focus,
        cx,
    ));
    if conflict.is_some() {
        controls = controls.child(div().text_color(theme.status_error).child("Conflict"));
    }
    result.child(controls)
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
        .child(
            div()
                .h(px(LABEL_LINE_HEIGHT))
                .text_size(px(BODY_SIZE))
                .child(binding.label),
        )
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
    // Recording is shown by the "Type shortcut" label and a focus-coloured ring, never an inverted fill.
    // The ring belongs to the recording state, so a pointer start shows it as well as a keyboard one.
    let button = if recording {
        div()
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.focus)
            .child(button.outline().on_click(click))
            .into_any_element()
    } else {
        button.ghost().on_click(click).into_any_element()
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
}
