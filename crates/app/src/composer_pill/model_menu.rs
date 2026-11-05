//! Anchored model list with informational text outside its keyboard selection.
#[cfg(test)]
mod tests;

use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Render, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, IconName, Selectable, Sizable, list::ListItem, tooltip::Tooltip};

use super::{ModelChoiceListener, ModelPickerChoice};
use crate::theme::{META_SIZE, Theme, spacing};

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<String>,
    handler: Option<ModelChoiceListener>,
    focus: FocusHandle,
    return_focus: FocusHandle,
    selected: usize,
    settings_highlighted: bool,
    theme: Theme,
}

impl ModelMenu {
    pub(super) fn new(
        choices: Vec<ModelPickerChoice>,
        status: Option<String>,
        handler: Option<ModelChoiceListener>,
        return_focus: FocusHandle,
        theme: &Theme,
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
            theme: *theme,
        }
    }

    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        status: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let highlighted_settings = self.settings_highlighted;
        let was_loading = self.status.as_deref()
            == Some(crate::shell::runtime_data::model_picker::LOADING_MODEL_STATUS);
        let highlighted_target = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice) || was_loading)
            .and_then(|choice| choice.target.clone());
        let is_loading = status.as_deref()
            == Some(crate::shell::runtime_data::model_picker::LOADING_MODEL_STATUS);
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
            && let (Some(target), Some(handler)) = (&choice.target, &self.handler)
        {
            handler(target, window, cx);
            cx.emit(DismissEvent);
        }
    }

    fn row(&self, index: usize, choice: &ModelPickerChoice, cx: &Context<Self>) -> ListItem {
        let reason = choice.disabled_reason.clone();
        let label = if choice.selected && !enabled(choice) {
            format!("{} · Saved", choice.label)
        } else {
            choice.label.clone()
        };
        ListItem::new(("model-choice", index))
            .accessibility_label(reason.as_ref().map_or_else(
                || format!("{label}, {}", choice.detail),
                |reason| format!("{label}, {}, unavailable: {reason}", choice.detail),
            ))
            .disabled(!enabled(choice))
            .selected(self.selected == index)
            .secondary_selected(self.selected == index)
            .confirmed(choice.selected)
            .check_icon(IconName::Check)
            .text_size(px(META_SIZE))
            .child(div().min_w_0().whitespace_normal().child(label))
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(self.theme.text_muted)
                    .child(choice.detail.clone()),
            )
            .when_some(reason, |row, reason| {
                row.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(self.theme.text_faint)
                        .child(reason),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_index = self.choices.len();
        div()
            .id("model-menu")
            .track_focus(&self.focus)
            .w(px(crate::theme::MODEL_MENU_MAX_WIDTH))
            .p(px(spacing::XS))
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .bg(self.theme.surface)
            .border_1()
            .border_color(self.theme.border)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers != gpui::Modifiers::default() {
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
            .when_some(self.status.clone(), |menu, status| {
                let unknown = status.contains("Unknown");
                menu.child(
                    div()
                        .id("model-session-status")
                        .aria_label(status.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .px(px(spacing::SM))
                        .py(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(if unknown {
                            self.theme.status_waiting
                        } else {
                            self.theme.text_muted
                        })
                        .child(status.clone())
                        .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx)),
                )
            })
            .children(
                self.choices
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| self.row(index, choice, cx)),
            )
            .child(
                ListItem::new("model-settings")
                    .text_size(px(META_SIZE))
                    .accessibility_label("Open Settings")
                    .selected(self.selected == settings_index)
                    .secondary_selected(self.selected == settings_index)
                    .border_t_1()
                    .border_color(self.theme.border)
                    .child("Open Settings")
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
                    .text_color(self.theme.text_muted)
                    .child("Applies to the next turn"),
            )
    }
}
