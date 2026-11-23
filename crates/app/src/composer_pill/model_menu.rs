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
mod render;
mod rows;
#[cfg(test)]
mod tests;

use super::model_warning;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, Window,
    prelude::*,
};
use gpui_component::input::{InputEvent, InputState};

use super::{ModelChoiceListener, ModelChoiceTarget, ModelMenuNotice, ModelPickerChoice};

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<ModelMenuNotice>,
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
        (choices, status): (Vec<ModelPickerChoice>, Option<ModelMenuNotice>),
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
        status: Option<ModelMenuNotice>,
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
        let was_loading = self.status_text() == Some(crate::model_picker::LOADING_MODEL_STATUS);
        let highlighted_target = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice) || was_loading)
            .and_then(|choice| choice.target.clone());
        let is_loading = matches!(
            status.as_ref(),
            Some(ModelMenuNotice::Text(text))
                if text == crate::model_picker::LOADING_MODEL_STATUS
        );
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

    fn status_text(&self) -> Option<&str> {
        match self.status.as_ref() {
            Some(ModelMenuNotice::Text(text)) => Some(text),
            _ => None,
        }
    }

    fn no_provider_state(&self) -> bool {
        self.status.is_none()
            && self.choices.len() == 1
            && self.choices.first().is_some_and(|choice| {
                matches!(choice.target, Some(ModelChoiceTarget::OpenSettings))
            })
    }

    fn no_search_state(&self) -> bool {
        self.no_provider_state()
            || matches!(
                self.status.as_ref(),
                Some(
                    ModelMenuNotice::SelectionUnavailableNoRoutes
                        | ModelMenuNotice::ChangeMayHaveBeenSavedNoRoutes
                        | ModelMenuNotice::ModelDetailsUnavailable
                        | ModelMenuNotice::SavedDetailsUnavailable { .. }
                )
            )
    }

    fn status_has_row(&self) -> bool {
        !matches!(
            self.status.as_ref(),
            Some(ModelMenuNotice::SelectionUnavailableWithRoutes)
        )
    }

    fn select_visible(&mut self, cx: &App) {
        let searching = !self.no_search_state() && !self.search.read(cx).value().is_empty();
        let loading = self.status_text() == Some(crate::model_picker::LOADING_MODEL_STATUS);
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
        let no_models = !self.no_search_state()
            && !self.search.read(cx).value().is_empty()
            && !visible.iter().any(|(_, choice)| is_model(choice));
        let prefix = usize::from(self.no_provider_state())
            + usize::from(self.status.is_some() && self.status_has_row())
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
                if !matches!(target, super::ModelChoiceTarget::RefreshSelection) {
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
        if self.no_search_state() {
            self.menu_focus.clone()
        } else {
            self.search.focus_handle(cx)
        }
    }
}
impl EventEmitter<DismissEvent> for ModelMenu {}
