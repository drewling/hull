//! Anchored model list with informational text outside its keyboard selection.
const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
#[cfg(test)]
mod tests;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, ScrollHandle,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    list::ListItem,
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

use super::{ModelChoiceListener, ModelPickerChoice};
use crate::theme::{META_SIZE, spacing};

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<String>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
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
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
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
        let highlighted_settings = self.settings_highlighted;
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
            || choice.detail.to_lowercase().contains(&query)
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
        let indices: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                (enabled(choice) && self.visible(choice, cx)).then_some(index)
            })
            .chain(std::iter::once(self.choices.len()))
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.settings_highlighted = self.selected == self.choices.len();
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
        let prefix = usize::from(self.status.is_some()) + usize::from(no_models);
        let row = visible
            .iter()
            .position(|(index, _)| *index == self.selected)
            .unwrap_or(visible.len());
        self.scroll.scroll_to_item(prefix + row);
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

    fn item(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        cx: &Context<Self>,
    ) -> gpui_kit::base::Button {
        let model_choice = is_model(choice);
        gpui_kit::base::Button::new(("model-choice-action", index))
            .role(if model_choice {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(model_choice, |item| {
                item.aria_toggled(choice.selected.into())
            })
            .accessibility_label(choice_accessible_label(choice))
            .disabled(!enabled(choice))
            .focusable(false)
            .tab_stop(false)
            .w_full()
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
    }

    fn row(&self, index: usize, choice: &ModelPickerChoice, cx: &Context<Self>) -> ListItem {
        if matches!(choice.target, Some(super::ModelChoiceTarget::Retry)) {
            return self.retry_row(index, choice, cx);
        }
        let visible_reason = choice
            .disabled_reason
            .clone()
            .filter(|reason| reason != crate::model_picker::SELECTION_LOAD_FAILED);
        let label = if choice.selected && !enabled(choice) {
            format!("{} · Saved", choice.label)
        } else {
            choice.label.clone()
        };
        ListItem::new(("model-choice", index))
            .w_full()
            .disabled(!enabled(choice))
            .selected(self.selected == index)
            .secondary_selected(self.selected == index)
            .text_size(px(META_SIZE))
            .confirmed(choice.selected && enabled(choice))
            .check_icon(IconName::Check)
            .child(
                div()
                    .id(("model-choice-label", index))
                    .min_w_0()
                    // A disabled list row turns all its text muted; the saved row is the current state, not an
                    // unavailable option, so its label keeps normal ink (detail and reason stay quiet).
                    .when(choice.selected && !enabled(choice), |label| {
                        label.text_color(cx.hull_theme().text)
                    })
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(label.clone())
                    .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
            )
            .when(!choice.detail.is_empty(), |row| {
                row.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(cx.hull_theme().text_muted)
                        .child(choice.detail.clone()),
                )
            })
            .when_some(visible_reason, |row, reason| {
                row.child(
                    div()
                        .id(("model-choice-reason", index))
                        .debug_selector(|| "model-choice-disabled-reason".to_owned())
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(cx.hull_theme().text_faint)
                        .child(reason),
                )
            })
    }

    fn retry_row(&self, index: usize, choice: &ModelPickerChoice, cx: &Context<Self>) -> ListItem {
        ListItem::new(("model-choice", index))
            .w_full()
            .selected(self.selected == index)
            .secondary_selected(self.selected == index)
            .text_size(px(META_SIZE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .child(choice.label.clone()),
                    )
                    .child(
                        div()
                            .id(("model-retry", index))
                            .debug_selector(|| "model-selection-retry".to_owned())
                            .h(px(crate::theme::CONTROL_HEIGHT_SM))
                            .px(px(spacing::SM))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(cx.hull_theme().border)
                            .rounded(px(crate::theme::CONTROL_RADIUS))
                            .child("Retry"),
                    ),
            )
    }
}

fn choice_accessible_label(choice: &ModelPickerChoice) -> String {
    let label = if choice.selected && !enabled(choice) {
        format!("{} · Saved", choice.label)
    } else {
        choice.label.clone()
    };
    let route = match &choice.target {
        Some(super::ModelChoiceTarget::Configured(hull_core::SeatModelTarget::Explicit(route))) => {
            Some(route.route_id.as_str())
        }
        Some(super::ModelChoiceTarget::Catalog { source_route, .. }) => Some(source_route.as_str()),
        _ => None,
    };
    let detail = route.map_or_else(
        || choice.detail.clone(),
        |route| format!("{}, route {route}", choice.detail),
    );
    if matches!(choice.target, Some(super::ModelChoiceTarget::Retry)) {
        "Couldn't load saved selection. Retry".to_owned()
    } else if let Some(reason) = &choice.disabled_reason {
        format!("{label}, {detail}, unavailable: {reason}")
    } else {
        format!("{label}, {detail}")
    }
}

fn is_model(choice: &ModelPickerChoice) -> bool {
    matches!(
        choice.target,
        Some(super::ModelChoiceTarget::Configured(_) | super::ModelChoiceTarget::Catalog { .. })
    )
}

fn enabled(choice: &ModelPickerChoice) -> bool {
    choice.disabled_reason.is_none() && choice.target.is_some()
}

impl Focusable for ModelMenu {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}
impl EventEmitter<DismissEvent> for ModelMenu {}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_index = self.choices.len();
        let search_label = if let Some(choice) = self.choices.get(self.selected) {
            format!(
                "Search models. Highlighted: {}",
                choice_accessible_label(choice)
            )
        } else if self.selected == settings_index {
            "Search models. Highlighted: Manage providers".to_owned()
        } else {
            "Search models. No model highlighted".to_owned()
        };
        let viewport = window.viewport_size();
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
        let no_models = !self.search.read(cx).value().is_empty()
            && !rows
                .iter()
                .any(|(index, _)| self.choices.get(*index).is_some_and(is_model));
        div()
            .id("model-menu")
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .w((viewport.width - px(spacing::MD * 2.0)).min(px(MODEL_MENU_MAX_WIDTH)))
            .max_h(viewport.height * 0.6)
            .p(px(spacing::XXS))
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .min_w_0()
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .bg(cx.hull_theme().surface)
            .border_1()
            .border_color(cx.hull_theme().border)
            .on_action(
                cx.listener(|_, _: &gpui_kit::base::actions::Cancel, _, cx| {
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
                    "escape" => cx.emit(DismissEvent),
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(Input::new(&self.search).aria_label(search_label).w_full())
            .child(
                div()
                    .id("model-menu-results")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when_some(self.status.clone(), |menu, status| {
                        let unknown = status.contains("Unknown");
                        let displayed = if status.starts_with("Local session: Unknown") {
                            "Connection not checked".to_owned()
                        } else {
                            status.clone()
                        };
                        let loading = status == crate::model_picker::LOADING_MODEL_STATUS;
                        menu.child(
                            div()
                                .id("model-session-status")
                                .flex()
                                .items_center()
                                .gap(px(spacing::XS))
                                .when(loading, |row| {
                                    row.child(crate::hull_spinner::hull_spinner(
                                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                                        false,
                                        cx,
                                    ))
                                })
                                .aria_label(displayed.clone())
                                .min_w_0()
                                .whitespace_normal()
                                .px(px(spacing::SM))
                                .py(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .text_color(if unknown {
                                    cx.hull_theme().status_waiting
                                } else {
                                    cx.hull_theme().text_muted
                                })
                                .child(div().min_w_0().whitespace_normal().child(displayed))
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
                                            .px(px(spacing::SM))
                                            .py(px(spacing::XS))
                                            .text_size(px(META_SIZE))
                                            .text_color(cx.hull_theme().text_muted)
                                            .child(heading),
                                    )
                                })
                                .child(
                                    self.item(index, choice, cx)
                                        .child(self.row(index, choice, cx)),
                                )
                        })
                    }))
                    .child(
                        ListItem::new("model-settings")
                            .role(gpui::Role::MenuItem)
                            .text_size(px(META_SIZE))
                            .accessibility_label("Manage providers")
                            .selected(self.selected == settings_index)
                            .secondary_selected(self.selected == settings_index)
                            .border_t_1()
                            .border_color(cx.hull_theme().border)
                            .child("Manage providers…")
                            .suffix(|_, _| Icon::new(IconName::Settings).small())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(settings_index, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .px(px(spacing::SM))
                            .py(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .child("Applies to the next turn"),
                    ),
            )
    }
}
