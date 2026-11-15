//! Anchored model list with informational text outside its keyboard selection.
#[cfg(test)]
mod tests;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Render, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, IconName, Selectable, Sizable, list::ListItem, tooltip::Tooltip};

use super::{ModelChoiceListener, ModelPickerChoice};
use crate::theme::{META_SIZE, spacing};

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<String>,
    handler: Option<ModelChoiceListener>,
    focus: FocusHandle,
    return_focus: FocusHandle,
    selected: usize,
    settings_highlighted: bool,
}

impl ModelMenu {
    pub(super) fn new(
        choices: Vec<ModelPickerChoice>,
        status: Option<String>,
        handler: Option<ModelChoiceListener>,
        return_focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected = choices
            .iter()
            .position(|choice| choice.selected && enabled(choice))
            .or_else(|| choices.iter().position(enabled))
            .unwrap_or(choices.len());
        Self {
            choices,
            status,
            handler,
            focus: cx.focus_handle(),
            return_focus,
            selected,
            settings_highlighted: false,
        }
    }

    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        status: Option<String>,
        cx: &mut Context<Self>,
    ) {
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
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let indices: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| enabled(choice).then_some(index))
            .chain(std::iter::once(self.choices.len()))
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.settings_highlighted = self.selected == self.choices.len();
            cx.notify();
        }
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
        let label = if choice.selected && !enabled(choice) {
            format!("{} · Saved", choice.label)
        } else {
            choice.label.clone()
        };
        let route = match &choice.target {
            Some(super::ModelChoiceTarget::Configured(hull_core::SeatModelTarget::Explicit(
                route,
            ))) => Some(route.route_id.as_str()),
            Some(super::ModelChoiceTarget::Catalog { source_route, .. }) => {
                Some(source_route.as_str())
            }
            _ => None,
        };
        let detail = route.map_or_else(
            || choice.detail.clone(),
            |route| format!("{}, route {route}", choice.detail),
        );
        let model_choice = matches!(
            &choice.target,
            Some(
                super::ModelChoiceTarget::Configured(_) | super::ModelChoiceTarget::Catalog { .. }
            )
        );
        gpui_kit::base::Button::new(("model-choice-action", index))
            .role(if model_choice {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(model_choice, |item| {
                item.aria_toggled(choice.selected.into())
            })
            .when(self.selected == index, |item| item.aria_active_descendant())
            .accessibility_label(
                if matches!(choice.target, Some(super::ModelChoiceTarget::Retry)) {
                    "Couldn't load saved selection. Retry".to_owned()
                } else if let Some(reason) = &choice.disabled_reason {
                    format!("{label}, {detail}, unavailable: {reason}")
                } else {
                    format!("{label}, {detail}")
                },
            )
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

fn enabled(choice: &ModelPickerChoice) -> bool {
    choice.disabled_reason.is_none() && choice.target.is_some()
}

impl Focusable for ModelMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EventEmitter<DismissEvent> for ModelMenu {}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_index = self.choices.len();
        let viewport = window.viewport_size();
        div()
            .id("model-menu")
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .track_focus(&self.focus)
            .w(
                (viewport.width - px(spacing::MD * 2.0))
                    .min(px(crate::theme::MODEL_MENU_MAX_WIDTH)),
            )
            .max_h(viewport.height * 0.6)
            .overflow_y_scroll()
            .p(px(spacing::XS))
            .flex()
            .flex_col()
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
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers != gpui::Modifiers::default() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.step(false, cx),
                    "down" => this.step(true, cx),
                    "enter" | "space" => this.activate(this.selected, window, cx),
                    "escape" => cx.emit(DismissEvent),
                    "tab" => {
                        cx.emit(DismissEvent);
                        return;
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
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
                                crate::theme::HULL_SPINNER_INLINE_SIZE,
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
                        .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx)),
                )
            })
            .children(self.choices.iter().enumerate().map(|(index, choice)| {
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .when_some(choice.heading.clone(), |row, heading| {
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
            }))
            .child(
                ListItem::new("model-settings")
                    .role(gpui::Role::MenuItem)
                    .when(self.selected == settings_index, |item| {
                        item.aria_active_descendant()
                    })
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
            )
    }
}
