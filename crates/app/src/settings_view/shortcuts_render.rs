use gpui::{Context, FocusHandle, InteractiveElement, Keystroke, Window, div, prelude::*, px};
use gpui_component::{
    ElementExt as _, Sizable,
    button::ButtonVariants as _,
    h_flex,
    input::{Input, InputState},
    kbd::Kbd,
};

use crate::settings_view::SHORTCUT_ROW_HEIGHT;
use crate::theme::ActiveHullTheme as _;
use crate::{
    keymap::{self, ActionBinding, ActionId, KeymapState},
    theme::{BODY_SIZE, CONTROL_HEIGHT_SM, META_SIZE, spacing},
};
use gpui_kit::TestSupportExt as _;

/// The label's line, which the row's controls are centred on.
const LABEL_LINE_HEIGHT: f32 = 20.0;
/// The frame's 74px detail row includes the group's 1px top border.
const SHORTCUT_ROW_DETAIL_HEIGHT: f32 = SHORTCUT_ROW_HEIGHT + 29.0;

use super::{
    SettingsView,
    shortcuts_input::{ShortcutSaveIntent, normalize_query, row_matches_query},
};
use crate::components::{ActionVariant, settings_section, variant_button};
use gpui::AnyElement;

/// P3-20 shortcut field geometry from the live FigCraft values sheet.
const SHORTCUT_FIELD_RADIUS: f32 = 5.0;
const SHORTCUT_KEY_MIN_WIDTH: f32 = 34.0;
const SHORTCUT_RECORDING_FIELD_WIDTH: f32 = 98.0;

struct KeymapFileErrorToast;

impl SettingsView {
    pub(super) fn schedule_keymap_error_toast(cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(view) = view.upgrade() {
                let handle = view.read(cx).window_handle;
                handle
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| view.sync_keymap_error_toast(window, cx));
                    })
                    .ok();
            }
        });
    }

    fn sync_keymap_error_toast(&mut self, window: &Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let has_error = cx
            .try_global::<KeymapState>()
            .is_some_and(|keymap| keymap.file_error_line.is_some());
        if !has_error {
            self.keymap_error_shown = false;
        }
        if !has_error || !self.visible || self.page != super::SettingsPage::Shortcuts {
            window.remove_toast::<KeymapFileErrorToast>(cx);
        } else if !self.keymap_error_shown {
            self.show_keymap_error_toast(window, cx);
        }
    }

    fn show_keymap_error_toast(&mut self, window: &Window, cx: &mut Context<Self>) {
        use crate::toast_stack::{Notice, ToastWindowExt as _};
        if !self.visible
            || self.page != super::SettingsPage::Shortcuts
            || !cx
                .try_global::<KeymapState>()
                .is_some_and(|keymap| keymap.file_error_line.is_some())
        {
            return;
        }
        self.keymap_error_shown = true;
        window.push_toast(
            Notice::error()
                .id::<KeymapFileErrorToast>()
                .message("Keymap error. Defaults active; reopen after fixing.")
                .with_dismiss("dismiss-keymap-file-error"),
            cx,
        );
    }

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
        let trailing = Some(
            h_flex()
                .gap(px(spacing::XS))
                .when(keymap.file_error_line.is_some(), |actions| {
                    actions.child(
                        variant_button("keymap-error-reopen", ActionVariant::Quiet)
                            .text()
                            .label("Keymap error")
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.show_keymap_error_toast(window, cx);
                            })),
                    )
                })
                .child(open_keymap_file_button(cx))
                .into_any_element(),
        );
        let content = div()
            .debug_selector(|| "settings-shortcuts-page".to_owned())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(crate::components::settings_search_input(
                Input::new(&self.filter),
                cx,
            ))
            .when_some(
                self.shortcut_save_failure
                    .clone()
                    .filter(|failure| failure.dismissed.get()),
                |content, failure| {
                    content.child(
                        crate::components::action_button(
                            "retry-shortcut-save-context",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Small,
                        )
                        .label("Retry shortcut save")
                        .on_click(cx.listener(
                            move |view, _, window, cx| {
                                view.retry_shortcut_save(&failure, window, cx);
                            },
                        )),
                    )
                },
            )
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
    let quick_entry_off = cx
        .try_global::<crate::voice_preferences::VoicePreferences>()
        .is_some_and(|preferences| !preferences.quick_entry_shortcut);
    let hotkey_error = cx
        .try_global::<crate::quick_entry::HotkeyStatus>()
        .and_then(|status| status.error.clone());
    let mut groups = Vec::new();
    for (section, bindings) in ordered_shortcut_sections() {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut visible = bindings
            .into_iter()
            .filter(|binding| query.is_empty() || row_matches_query(binding, keymap, &query))
            .peekable();
        while let Some(binding) = visible.next() {
            let display = keymap::display_state_chord(binding.id, keymap)
                .unwrap_or_else(|| "Add shortcut".to_owned());
            let keystroke = keymap
                .chord(binding.id)
                .and_then(|chord| crate::keymap::parse_chord(chord).ok());
            let matching_conflict = conflicts
                .iter()
                .find(|(first, second)| *first == binding.id || *second == binding.id)
                .copied();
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
                            .map(|(_, notice)| notice.as_str())
                            .or(hotkey_error
                                .as_deref()
                                .filter(|_| binding.id == ActionId::QuickEntry)),
                        off: quick_entry_off && binding.id == ActionId::QuickEntry,
                        first: rows.is_empty(),
                        last: visible.peek().is_none(),
                    },
                    keymap,
                    weak,
                    &ChipFocus {
                        window,
                        chip: view.chip_focus.get(&binding.id),
                        scroll: &view.scroll,
                        was_focused: view.chip_was_focused.get(&binding.id),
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

fn open_keymap_file_button(cx: &mut Context<SettingsView>) -> impl IntoElement {
    crate::components::action_button(
        "open-keymap-file",
        crate::components::ActionVariant::Default,
        crate::components::ActionSize::Small,
    )
    .label(if cfg!(target_os = "macos") {
        "Show keymap file in Finder"
    } else {
        "Show keymap file"
    })
    .flex_shrink_0()
    .on_click(cx.listener(|this, _, _, cx| {
        if this.page == super::SettingsPage::Shortcuts {
            this.reveal_keymap_file(cx);
        }
    }))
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
            crate::components::action_button(
                format!("clear-shortcut-filter-{query}"),
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Default,
            )
            .label("Clear filter")
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.page == super::SettingsPage::Shortcuts
                    && this.filter == filter
                    && filter.read(cx).value() == query
                {
                    filter.update(cx, |input, cx| input.set_value("", window, cx));
                }
            })),
        )
}

pub(super) fn render_restore_defaults(cx: &mut Context<SettingsView>) -> impl IntoElement {
    crate::components::action_button(
        "restore-default-shortcuts",
        crate::components::ActionVariant::Quiet,
        crate::components::ActionSize::Default,
    )
    .label("Restore defaults")
    .on_click(cx.listener(move |this, _, window, cx| {
        if this.page == super::SettingsPage::Shortcuts {
            this.save_shortcut(ShortcutSaveIntent::RestoreDefaults, window, cx);
        }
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
        .id(format!(
            "shortcut-notice-{}",
            id.map_or("page", ActionId::key)
        ))
        .role(gpui::Role::Status)
        .aria_label(text.clone())
        .text_color(theme.text)
        .child(text)
}

fn render_group(title: &str, rows: Vec<gpui::AnyElement>, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .debug_selector(|| format!("shortcut-group-heading-{title}"))
                .text_size(px(BODY_SIZE))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_owned()),
        )
        .child(
            crate::components::outlined_surface(div(), theme)
                .debug_selector(|| format!("shortcut-group-rows-{title}"))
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
    /// The global shortcut is turned off: the row stays, dimmed, with its switch.
    off: bool,
    first: bool,
    last: bool,
}

fn render_row(
    row: ShortcutRow<'_>,
    state: &KeymapState,
    weak: &gpui::WeakEntity<SettingsView>,
    focus: &ChipFocus<'_>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let description = render_row_description(&row, cx);
    let ShortcutRow {
        binding,
        display,
        keystroke,
        conflict,
        recording,
        selected,
        keyboard_focus,
        notice,
        off,
        first,
        last,
    } = row;
    let id = binding.id;
    let customized = state.is_customized(id);
    let detail_row = recording || conflict.is_some() || notice.is_some();
    let row_selected = selected && !recording && notice.is_none();
    let min_height = if detail_row {
        SHORTCUT_ROW_DETAIL_HEIGHT
    } else {
        SHORTCUT_ROW_HEIGHT
    };
    // GPUI clips overflow to a rectangle; the row paints inside the group's 1 pt border.
    let radius = px(crate::theme::SURFACE_RADIUS - 1.);
    let mut row = crate::hull_row::HullRow::new(format!("shortcut-row-{}", binding.id.key()))
        .selected(row_selected)
        .keyboard_focused(keyboard_focus == Some(id))
        .min_h(px(min_height))
        .px(px(spacing::SM))
        .py(px(spacing::SM))
        .items_start()
        .gap(px(spacing::SM))
        .border_color(theme.border)
        .when(first, |row| row.rounded_t(radius))
        .when(last, |row| row.rounded_b(radius))
        .when(!first, gpui::Styled::border_t_1)
        .on_click({
            let weak = (*weak).clone();
            move |_, window, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| this.start_recording(id, window, cx))
                    .ok();
            }
        });
    if let Some((first, second)) = conflict {
        let other = if id == first { second } else { first };
        let other_label = keymap::binding(other).map_or("Unknown action", |binding| binding.label);
        row = row.tooltip(format!("Also bound to {other_label}"));
    }
    // Detail rows keep their first line aligned with the resting row and grow below it.
    let result = row.child(description);
    // The controls share the label's centre line, so they stay level with the label while the hint line
    // appears under it.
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
                    crate::components::action_button(
                        format!("shortcut-reset-{}", id.key()),
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Small,
                    )
                    .label("Reset")
                    .on_click(move |_, window, cx| {
                        // The view or window may already be closed.
                        weak.update(cx, |this, cx| this.reset(id, window, cx)).ok();
                        cx.stop_propagation();
                    }),
                ),
        );
    }
    controls = controls.child(div().when(off, |chip| chip.opacity(OFF_OPACITY)).child(
        render_shortcut_chip(
            &ShortcutChip {
                binding,
                display: &display,
                keystroke: keystroke.as_ref(),
                recording,
                weak,
                focus,
            },
            cx,
        ),
    ));
    if id == ActionId::QuickEntry {
        controls = controls.child(quick_entry_switch(!off, weak, cx));
    }
    if conflict.is_some() {
        controls = controls.child(div().text_color(theme.status_error).child("Conflict"));
    }
    result.child(controls)
}

fn render_row_description(row: &ShortcutRow<'_>, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let binding = row.binding;
    let id = binding.id;
    let conflict = row.conflict.map(|(first, second)| {
        let winner = keymap::binding(first).map_or("Unknown action", |binding| binding.label);
        let other = if id == first { second } else { first };
        let other_label = keymap::binding(other).map_or("Unknown action", |binding| binding.label);
        format!("Conflict with {other_label}. {winner} wins.")
    });
    let recording = "Press Escape to cancel. Backspace or Delete clears.";
    let details = conflict
        .as_deref()
        .into_iter()
        .chain(row.notice)
        .chain(row.recording.then_some(recording))
        .collect::<Vec<_>>();
    let has_detail = !details.is_empty();
    let status = format!("{}: {}", binding.label, details.join(" "));
    let context = if row.off {
        "Off. Turn on to open Quick Entry from any app."
    } else {
        binding.context
    };
    let label = div()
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
                    .line_height(px(crate::theme::SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(context),
            )
        });
    div()
        .id(format!("shortcut-feedback-{}", id.key()))
        .when(has_detail, |this| {
            this.role(gpui::Role::Status).aria_label(status)
        })
        .flex_1()
        .when(row.off, |this| this.opacity(OFF_OPACITY))
        .flex()
        .flex_col()
        .gap(px(if has_detail {
            spacing::SM
        } else {
            spacing::XXXS
        }))
        .child(label)
        .children(
            conflict
                .as_deref()
                .into_iter()
                .chain(row.notice)
                .map(|text| {
                    div()
                        .text_size(px(META_SIZE))
                        .line_height(px(crate::theme::SETTINGS_ROW_META_LINE_HEIGHT))
                        .text_color(theme.status_error)
                        .child(text.to_owned())
                }),
        )
        .when(row.recording, |this| {
            this.child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(crate::theme::SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(recording),
            )
        })
        .test_support()
}

/// Dimming for a shortcut that is turned off.
const OFF_OPACITY: f32 = 0.55;

fn quick_entry_switch(
    on: bool,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let weak = weak.clone();
    crate::components::toggle("shortcut-quick-entry-switch", on, false, cx)
        .accessibility_label("Open Quick Entry from any app")
        .tooltip(move |window, cx| {
            let text = if on {
                "Turn off the global shortcut"
            } else {
                "Turn on the global shortcut"
            };
            gpui_component::tooltip::Tooltip::new(text).build(window, cx)
        })
        .on_change(move |checked, _, _, cx| {
            // The view or window may already be closed.
            weak.update(cx, |view, cx| {
                view.notice = cx
                    .global_mut::<crate::voice_preferences::VoicePreferences>()
                    .set_quick_entry_shortcut(checked)
                    .err()
                    .map(|error| {
                        (
                            Some(ActionId::QuickEntry),
                            format!("Could not save the shortcut setting: {error}"),
                        )
                    });
                crate::quick_entry::sync_hotkey(cx);
                cx.notify();
            })
            .ok();
        })
}

struct ChipFocus<'a> {
    window: &'a Window,
    chip: Option<&'a FocusHandle>,
    scroll: &'a gpui::ScrollHandle,
    was_focused: Option<&'a std::rc::Rc<std::cell::Cell<bool>>>,
}

struct ShortcutChip<'a, 'window> {
    binding: &'a ActionBinding,
    display: &'a str,
    keystroke: Option<&'a Keystroke>,
    recording: bool,
    weak: &'a gpui::WeakEntity<SettingsView>,
    focus: &'a ChipFocus<'window>,
}

fn render_shortcut_chip(chip: &ShortcutChip<'_, '_>, cx: &gpui::App) -> impl IntoElement + use<> {
    let button = render_shortcut_button(chip, cx);
    let button =
        if let Some((chip_focus, was_focused)) = chip.focus.chip.zip(chip.focus.was_focused) {
            crate::theme::focus_ring(button, chip_focus, chip.focus.window, cx)
                .on_prepaint(crate::components::reveal_focused(
                    chip.focus.scroll.clone(),
                    chip_focus.clone(),
                    was_focused.clone(),
                ))
                .into_any_element()
        } else {
            button
        };
    div()
        .debug_selector(|| format!("shortcut-chip-{}", chip.binding.id.key()))
        .flex()
        .flex_col()
        .items_end()
        .gap(px(spacing::XXXS))
        .child(button)
}

fn render_shortcut_button(chip: &ShortcutChip<'_, '_>, cx: &gpui::App) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let action = chip.binding.id;
    let variant = if chip.recording || chip.keystroke.is_some() {
        ActionVariant::Default
    } else {
        ActionVariant::Quiet
    };
    variant_button(format!("shortcut-chip-{}", action.key()), variant)
        .small()
        .compact()
        .tab_stop(chip.focus.chip.is_none())
        .min_w(px(CONTROL_HEIGHT_SM))
        .when(chip.recording, |button| {
            button
                .w(px(SHORTCUT_RECORDING_FIELD_WIDTH))
                .h(px(CONTROL_HEIGHT_SM))
                .rounded(px(SHORTCUT_FIELD_RADIUS))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                        .child("Type shortcut"),
                )
        })
        .when_some(
            chip.keystroke.filter(|_| !chip.recording),
            |button, stroke| {
                button
                    .min_w(px(SHORTCUT_KEY_MIN_WIDTH))
                    .h(px(CONTROL_HEIGHT_SM))
                    .rounded(px(SHORTCUT_FIELD_RADIUS))
                    .px(px(spacing::ICON_GAP))
                    .text_color(theme.text)
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .child(Kbd::new(stroke.clone()).appearance(false)),
                    )
            },
        )
        .when(chip.keystroke.is_none() && !chip.recording, |button| {
            button.label(chip.display.to_owned())
        })
        .accessibility_label(if chip.recording {
            format!("Recording shortcut for {}", chip.binding.label)
        } else {
            format!(
                "Change shortcut for {}: {}",
                chip.binding.label,
                chip.keystroke
                    .map_or_else(|| chip.display.to_owned(), keymap::spoken_chord)
            )
        })
        .tooltip(format!("Change shortcut for {}", chip.binding.label))
        .when(chip.recording, |button| button.border_color(theme.focus))
        .on_click({
            let weak = chip.weak.clone();
            move |_, window, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| this.start_recording(action, window, cx))
                    .ok();
            }
        })
        .into_any_element()
}
