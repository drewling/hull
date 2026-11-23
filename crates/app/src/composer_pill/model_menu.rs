//! Anchored model list with informational text outside its keyboard selection.
pub(super) const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
// Cleaned FigCraft picker: 3px inside the 1px border, 28px rows on a 30px pitch, names inset 28px
// (32px from the menu edge), 10px right inset, 18px tags; headings sit at 10px, with a 16px provider mark and a 6px gap when the provider has one.
pub(super) const MODEL_MENU_PADDING: f32 = 3.0;
pub(super) const MODEL_ROW_HEIGHT: f32 = 28.0;
pub(super) const MODEL_ROW_GAP: f32 = 2.0;
pub(super) const MODEL_ROW_INSET_LEFT: f32 = 28.0;
pub(super) const MODEL_ROW_INSET_RIGHT: f32 = 10.0;
pub(super) const MODEL_HEADING_INSET: f32 = 10.0;
pub(super) const MODEL_HEADING_HEIGHT: f32 = 32.0;
pub(super) const MODEL_TAG_HEIGHT: f32 = 18.0;
pub(super) const MODEL_TAG_PADDING: f32 = 6.0;
pub(super) const MODEL_ICON_SIZE: f32 = 16.0;
pub(super) const MODEL_ACTION_ICON_SIZE: f32 = 14.0;
pub(super) const MODEL_NOT_CONNECTED_HEIGHT: f32 = 30.0;
pub(super) const MODEL_NOT_CONNECTED_LABEL_SIZE: f32 = 11.0;
pub(super) const MODEL_DIVIDER_HEIGHT: f32 = 1.0;
pub(super) const MODEL_SKELETON_WIDTHS: [f32; 3] = [150.0, 104.0, 128.0];
pub(super) const MODEL_SKELETON_HEIGHT: f32 = 10.0;
mod rows;
#[cfg(test)]
mod tests;

use super::model_warning;
use rows::{choice_accessible_label, loading_status, provider_mark};

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, ScrollHandle,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

use super::{ModelChoiceListener, ModelChoiceTarget, ModelPickerChoice};
use crate::theme::{LABEL_SIZE, META_SIZE, spacing};

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<String>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
    menu_focus: FocusHandle,
    return_focus: FocusHandle,
    selected: usize,
    settings_highlighted: bool,
    scroll: ScrollHandle,
}

impl ModelMenu {
    pub(super) fn new(
        (choices, status): (Vec<ModelPickerChoice>, Option<String>),
        handler: Option<ModelChoiceListener>,
        return_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected = choices
            .iter()
            .position(|choice| choice.selected && enabled(choice))
            .or_else(|| choices.iter().position(enabled))
            .unwrap_or(choices.len());
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models…"));
        let menu_focus = cx.focus_handle().tab_stop(false);
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.select_visible(cx);
                this.reveal_selected(cx);
                cx.notify();
            }
        })
        .detach();
        let menu = Self {
            choices,
            status,
            handler,
            search,
            menu_focus,
            return_focus,
            selected,
            settings_highlighted: false,
            scroll: ScrollHandle::new(),
        };
        menu.reveal_selected(cx);
        menu
    }

    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        status: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let contents_changed = self.choices != choices || self.status != status;
        let no_provider = status.is_none()
            && choices.len() == 1
            && choices.first().is_some_and(|choice| {
                matches!(choice.target, Some(ModelChoiceTarget::OpenSettings))
            });
        let highlighted_settings = self.settings_highlighted && !no_provider;
        self.settings_highlighted = highlighted_settings;
        let was_loading = self.status.as_deref() == Some(crate::model_picker::LOADING_MODEL_STATUS);
        let highlighted_target = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice) || was_loading)
            .and_then(|choice| choice.target.clone());
        let is_loading = status.as_deref() == Some(crate::model_picker::LOADING_MODEL_STATUS);
        self.choices = choices;
        self.status = status;
        self.selected = if highlighted_settings {
            self.choices.len()
        } else {
            highlighted_target
                .as_ref()
                .and_then(|target| {
                    self.choices.iter().position(|choice| {
                        (enabled(choice) || is_loading) && choice.target.as_ref() == Some(target)
                    })
                })
                .or_else(|| {
                    self.choices
                        .iter()
                        .position(|choice| choice.selected && enabled(choice))
                })
                .or_else(|| self.choices.iter().position(enabled))
                .unwrap_or(self.choices.len())
        };
        self.select_visible(cx);
        if contents_changed {
            self.reveal_selected(cx);
        }
        cx.notify();
    }

    fn visible(&self, choice: &ModelPickerChoice, cx: &App) -> bool {
        let query = self.search.read(cx).value().to_lowercase();
        query.is_empty()
            || !is_model(choice)
            || choice.label.to_lowercase().contains(&query)
            || choice
                .heading
                .as_ref()
                .is_some_and(|heading| heading.to_lowercase().contains(&query))
            || choice
                .route_label
                .as_ref()
                .is_some_and(|label| label.to_lowercase().contains(&query))
    }

    fn no_provider_state(&self) -> bool {
        self.status.is_none()
            && self.choices.len() == 1
            && self.choices.first().is_some_and(|choice| {
                matches!(choice.target, Some(ModelChoiceTarget::OpenSettings))
            })
    }

    fn select_visible(&mut self, cx: &App) {
        let searching = !self.search.read(cx).value().is_empty();
        let loading = self.status.as_deref() == Some(crate::model_picker::LOADING_MODEL_STATUS);
        let current_visible = self.choices.get(self.selected).is_some_and(|choice| {
            (enabled(choice) || loading)
                && self.visible(choice, cx)
                && (!searching || is_model(choice))
        });
        if (searching || !self.settings_highlighted) && !current_visible {
            self.selected = self
                .choices
                .iter()
                .position(|choice| {
                    enabled(choice) && self.visible(choice, cx) && (!searching || is_model(choice))
                })
                .unwrap_or(self.choices.len() + usize::from(searching));
            self.settings_highlighted = self.selected == self.choices.len();
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let settings_index = (!self.no_provider_state()).then_some(self.choices.len());
        let indices: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                (enabled(choice) && self.visible(choice, cx)).then_some(index)
            })
            .chain(settings_index)
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.settings_highlighted = settings_index == Some(self.selected);
            self.reveal_selected(cx);
            cx.notify();
        }
    }

    fn reveal_selected(&self, cx: &App) {
        if self.selected > self.choices.len() {
            return;
        }
        let visible: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| self.visible(choice, cx))
            .collect();
        let no_models = !self.search.read(cx).value().is_empty()
            && !visible.iter().any(|(_, choice)| is_model(choice));
        let prefix = usize::from(self.no_provider_state())
            + usize::from(self.status.is_some())
            + usize::from(no_models);
        let row = visible
            .iter()
            .position(|(index, _)| *index == self.selected)
            .unwrap_or(visible.len());
        let index = if self.selected == self.choices.len() {
            prefix + visible.len() + 1
        } else {
            prefix + row
        };
        self.scroll.scroll_to_item(index);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index == self.choices.len() {
            self.return_focus.focus(window, cx);
            cx.emit(DismissEvent);
            window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
        } else if let Some(choice) = self.choices.get(index).filter(|choice| enabled(choice))
            && let Some(target) = &choice.target
        {
            if matches!(target, super::ModelChoiceTarget::OpenSettings) {
                self.return_focus.focus(window, cx);
                cx.emit(DismissEvent);
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            } else if let Some(handler) = &self.handler {
                handler(target, window, cx);
                if !matches!(target, super::ModelChoiceTarget::Retry) {
                    self.return_focus.focus(window, cx);
                    cx.emit(DismissEvent);
                }
            }
        }
    }
}

/// The saved row for a route that no longer exists; shown as a block, never as a row.
pub(super) fn is_removed(choice: &ModelPickerChoice) -> bool {
    choice.target.is_none() && choice.label == crate::model_picker::REMOVED_MODEL_LABEL
}

pub(super) fn is_model(choice: &ModelPickerChoice) -> bool {
    matches!(
        choice.target,
        Some(super::ModelChoiceTarget::Configured(_) | super::ModelChoiceTarget::Catalog { .. })
    )
}

pub(super) fn enabled(choice: &ModelPickerChoice) -> bool {
    !choice.disabled && choice.disabled_reason.is_none() && choice.target.is_some()
}

impl Focusable for ModelMenu {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.no_provider_state() {
            self.menu_focus.clone()
        } else {
            self.search.focus_handle(cx)
        }
    }
}
impl EventEmitter<DismissEvent> for ModelMenu {}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_index = self.choices.len();
        let search_label = if let Some(choice) = self.choices.get(self.selected) {
            format!(
                "Search models. Highlighted: {}",
                choice_accessible_label(choice, self.route_suffix(self.selected).as_deref())
            )
        } else if self.selected == settings_index {
            "Search models. Highlighted: Manage providers…".to_owned()
        } else {
            "Search models. No model highlighted".to_owned()
        };
        let viewport = window.viewport_size();
        let keyboard = window.last_input_was_keyboard();
        let no_provider = self.no_provider_state();
        let mut pending_heading = None;
        let rows: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                if choice.heading.is_some() {
                    pending_heading = choice.heading.clone();
                }
                self.visible(choice, cx)
                    .then(|| (index, pending_heading.take()))
            })
            .collect();
        let no_models = !no_provider
            && !self.search.read(cx).value().is_empty()
            && !rows
                .iter()
                .any(|(index, _)| self.choices.get(*index).is_some_and(is_model));
        div()
            .id("model-menu")
            .when(no_provider, |menu| {
                menu.track_focus(&self.menu_focus).focusable()
            })
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .w((viewport.width - px(spacing::MD * 2.0)).min(px(MODEL_MENU_MAX_WIDTH)))
            .max_h(viewport.height * 0.6)
            .p(px(MODEL_MENU_PADDING))
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(crate::theme::SURFACE_RADIUS))
            .bg(cx.hull_theme().raised)
            .border_1()
            .border_color(cx.hull_theme().border)
            .shadow(vec![crate::theme::menu_shadow()])
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    this.return_focus.focus(window, cx);
                    cx.emit(DismissEvent);
                    cx.stop_propagation();
                }),
            )
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if event.keystroke.key == "tab"
                    && !modifiers.alt
                    && !modifiers.control
                    && !modifiers.platform
                    && !modifiers.function
                {
                    cx.emit(DismissEvent);
                    return;
                }
                if modifiers != gpui::Modifiers::default() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.step(false, cx),
                    "down" => this.step(true, cx),
                    "enter" => this.activate(this.selected, window, cx),
                    "space" if this.no_provider_state() => this.activate(this.selected, window, cx),
                    "escape" => {
                        this.return_focus.focus(window, cx);
                        cx.emit(DismissEvent);
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .when(!no_provider, |menu| {
                menu.child(
                    div()
                        .h(px(MODEL_ROW_HEIGHT))
                        .flex_shrink_0()
                        .px(px(spacing::XS))
                        .border_b_1()
                        .border_color(cx.hull_theme().border)
                        .child(
                            Input::new(&self.search)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .size(px(MODEL_ICON_SIZE))
                                        .text_color(cx.hull_theme().text_muted),
                                )
                                .small()
                                .text_size(px(crate::theme::BODY_SIZE))
                                .aria_label(search_label)
                                .w_full(),
                        ),
                )
            })
            .child(
                div()
                    .id("model-menu-results")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(no_provider, |menu| {
                        menu.child(rows::not_connected_status(cx))
                    })
                    .when_some(self.status.clone(), |menu, status| {
                        if status == crate::model_picker::LOADING_MODEL_STATUS {
                            return menu.child(loading_status(cx));
                        }
                        if status == crate::model_picker::MODEL_DISCOVERY_FAILED
                            || status == crate::model_picker::MODEL_DISCOVERY_TIMED_OUT
                        {
                            return menu
                                .child(super::model_warning::discovery_warning(&status, cx));
                        }
                        menu.child(
                            div()
                                .id("model-session-status")
                                .flex()
                                .items_center()
                                .gap(px(spacing::XS))
                                .aria_label(status.clone())
                                .min_w_0()
                                .whitespace_normal()
                                .px(px(spacing::SM))
                                .py(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .text_color(cx.hull_theme().text_muted)
                                .child(div().min_w_0().whitespace_normal().child(status.clone()))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(status.clone()).build(window, cx)
                                }),
                        )
                    })
                    .when(no_models, |menu| {
                        // Say what was searched for and offer the one way out, as the approved frame does.
                        let message = format!("No models match “{}”", self.search.read(cx).value());
                        menu.child(
                            div()
                                .id("model-no-matches")
                                .role(gpui::Role::Status)
                                .aria_label(message.clone())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(spacing::SM))
                                .px(px(spacing::SM))
                                .py(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .text_color(cx.hull_theme().text_muted)
                                .child(div().min_w_0().truncate().child(message))
                                .child(
                                    Button::new("model-search-clear")
                                        .label("Clear search")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.search.update(cx, |search, cx| {
                                                search.set_value("", window, cx);
                                            });
                                        })),
                                )
                                .test_support(),
                        )
                    })
                    .children(rows.into_iter().filter_map(|(index, heading)| {
                        self.choices.get(index).map(|choice| {
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .when_some(heading, |row, heading| {
                                    row.child(
                                        div()
                                            .h(px(MODEL_HEADING_HEIGHT))
                                            .flex()
                                            .items_end()
                                            .gap(px(MODEL_TAG_PADDING))
                                            .pb(px(spacing::XXS))
                                            .pl(px(MODEL_HEADING_INSET))
                                            .when_some(
                                                provider_mark(&heading, cx.hull_theme().dark),
                                                |row, (path, color)| {
                                                    row.child(
                                                        gpui::svg()
                                                            .path(path)
                                                            .size(px(MODEL_ICON_SIZE))
                                                            .text_color(gpui::rgb(color))
                                                            .flex_shrink_0(),
                                                    )
                                                },
                                            )
                                            .text_size(px(LABEL_SIZE))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(cx.hull_theme().text_faint)
                                            .child(heading),
                                    )
                                })
                                .pb(px(MODEL_ROW_GAP))
                                .child(if is_removed(choice) {
                                    model_warning::removed_notice(choice, cx).into_any_element()
                                } else {
                                    self.item(index, choice, cx)
                                        .child(self.row(index, choice, keyboard, cx))
                                        .into_any_element()
                                })
                        })
                    }))
                    .when(!no_provider, |menu| {
                        menu.child(
                            div()
                                .id("model-menu-divider")
                                .h(px(MODEL_DIVIDER_HEIGHT))
                                .w_full()
                                .mb(px(MODEL_ROW_GAP))
                                .bg(cx.hull_theme().border),
                        )
                        .child(
                            div()
                                .id("model-settings")
                                .role(gpui::Role::MenuItem)
                                .aria_label("Manage providers…")
                                .h(px(MODEL_ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(px(spacing::SM))
                                .pl(px(MODEL_TAG_PADDING))
                                .pr(px(MODEL_ROW_INSET_RIGHT))
                                .rounded(px(crate::theme::CONTROL_RADIUS))
                                .text_size(px(crate::theme::BODY_SIZE))
                                .when(self.selected == settings_index && keyboard, |row| {
                                    row.bg(cx.hull_theme().hover).shadow(vec![
                                        gpui::BoxShadow::new(
                                            gpui::Pixels::ZERO,
                                            gpui::Pixels::ZERO,
                                            cx.hull_theme().focus.into(),
                                        )
                                        .spread_radius(px(spacing::XXXS))
                                        .inset(),
                                    ])
                                })
                                .hover(|row| row.bg(cx.hull_theme().hover))
                                .cursor_pointer()
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::SlidersHorizontal)
                                        .size(px(MODEL_ACTION_ICON_SIZE)),
                                )
                                .child("Manage providers…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.activate(settings_index, window, cx);
                                }))
                                .test_support(),
                        )
                    }),
            )
    }
}
