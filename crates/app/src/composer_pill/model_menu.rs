//! Anchored model list with informational text outside its keyboard selection.
pub(super) const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
// Model labels align with provider headings at 36px from the menu edge; rows retain
// the shared menu padding around that content.
pub(super) const MODEL_ROW_GAP: f32 = 2.0;
pub(super) const MODEL_HEADING_INSET: f32 = 10.0;
pub(super) const MODEL_HEADING_HEIGHT: f32 = 30.0;
pub(super) const MODEL_TAG_PADDING: f32 = 6.0;
pub(super) const MODEL_ICON_SIZE: f32 = 16.0;
pub(super) const MODEL_ACTION_ICON_SIZE: f32 = 14.0;
pub(super) const MODEL_NOT_CONNECTED_HEIGHT: f32 = 30.0;
pub(super) const MODEL_NOT_CONNECTED_LABEL_SIZE: f32 = 11.0;
pub(super) const MODEL_DIVIDER_HEIGHT: f32 = 1.0;
mod render;
mod rows;
pub(super) use rows::provider_mark;
#[cfg(test)]
mod tests;

use super::model_warning;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, Window,
    prelude::*,
};
use gpui_component::input::{InputEvent, InputState};

use super::{
    ModelChoiceListener, ModelChoiceTarget, ModelMenuNotice, ModelPickerChoice,
    ModelPickerChoiceStyle,
};

type FallbackScroll = (ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>);

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<ModelMenuNotice>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
    menu_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    selected: usize,
    settings_highlighted: bool,
    show_settings: bool,
    scroll: ScrollHandle,
    model_scroll: gpui::UniformListScrollHandle,
    pub(crate) fallback_scroll: FallbackScroll,
    fallback_reveal_pending: std::rc::Rc<std::cell::Cell<bool>>,
    was_fallback: bool,
    initial_reveal_pending: bool,
}

impl ModelMenu {
    pub(crate) fn new(
        (choices, status, show_settings, fallback_scroll): (
            Vec<ModelPickerChoice>,
            Option<ModelMenuNotice>,
            bool,
            FallbackScroll,
        ),
        handler: Option<ModelChoiceListener>,
        return_focus: Option<FocusHandle>,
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
                if this.fallback_scroll.1.get() {
                    this.fallback_reveal_pending.set(true);
                }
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
            show_settings,
            scroll: ScrollHandle::new(),
            model_scroll: gpui::UniformListScrollHandle::default(),
            fallback_scroll,
            fallback_reveal_pending: std::rc::Rc::new(std::cell::Cell::new(false)),
            was_fallback: false,
            initial_reveal_pending: !show_settings,
        };
        menu.reveal_selected(cx);
        if !show_settings {
            cx.on_next_frame(window, |menu, _, cx| {
                if std::mem::take(&mut menu.initial_reveal_pending) {
                    menu.reveal_selected(cx);
                    cx.notify();
                }
            });
        }
        menu
    }

    pub(crate) fn enter_inline(&mut self) {
        if self.fallback_scroll.1.replace(false) {
            self.scroll.set_offset(self.fallback_scroll.0.offset());
        }
    }

    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        status: Option<ModelMenuNotice>,
        cx: &mut Context<Self>,
    ) {
        let contents_changed = self.choices != choices || self.status != status;
        let previous_selection = self.selected;
        let highlighted_target = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice))
            .and_then(|choice| choice.target.clone());
        self.choices = choices;
        self.status = status;
        if !self.has_settings_footer() {
            self.settings_highlighted = false;
        }
        self.selected = if self.settings_highlighted {
            self.choices.len()
        } else {
            highlighted_target
                .as_ref()
                .and_then(|target| {
                    self.choices.iter().position(|choice| {
                        enabled(choice) && choice.target.as_ref() == Some(target)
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
            if self.fallback_scroll.1.get() && self.selected != previous_selection {
                self.fallback_reveal_pending.set(true);
            }
            self.reveal_selected(cx);
        }
        cx.notify();
    }

    fn visible(choice: &ModelPickerChoice, query: &str) -> bool {
        query.is_empty()
            || !is_model(choice)
            || choice.label.to_lowercase().contains(query)
            || choice
                .heading
                .as_ref()
                .is_some_and(|heading| heading.to_lowercase().contains(query))
            || choice
                .route_label
                .as_ref()
                .is_some_and(|label| label.to_lowercase().contains(query))
    }

    fn no_provider_state(&self) -> bool {
        self.status.is_none()
            && self.choices.len() == 1
            && self.choices.first().is_some_and(|choice| {
                matches!(choice.target, Some(ModelChoiceTarget::OpenSettings))
                    && choice.style != ModelPickerChoiceStyle::InlineRetry
            })
    }

    fn has_settings_footer(&self) -> bool {
        self.show_settings && !self.no_provider_state()
    }

    fn no_search_state(&self) -> bool {
        self.no_provider_state()
            || matches!(
                self.status.as_ref(),
                Some(
                    ModelMenuNotice::SelectionUnavailableNoRoutes
                        | ModelMenuNotice::ModelDetailsUnavailable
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
        let query = self.search.read(cx).value().to_lowercase();
        let searching = !self.no_search_state() && !query.is_empty();
        let current_visible = self.choices.get(self.selected).is_some_and(|choice| {
            enabled(choice)
                && Self::visible(choice, &query)
                && (!searching
                    || is_model(choice)
                    || choice.style == ModelPickerChoiceStyle::InlineRetry)
        });
        if (searching || !self.settings_highlighted) && !current_visible {
            self.selected = self
                .choices
                .iter()
                .position(|choice| {
                    enabled(choice)
                        && Self::visible(choice, &query)
                        && (!searching
                            || is_model(choice)
                            || choice.style == ModelPickerChoiceStyle::InlineRetry)
                })
                .unwrap_or(self.choices.len() + usize::from(searching));
            self.settings_highlighted = self.selected == self.choices.len();
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let settings_index = self.has_settings_footer().then_some(self.choices.len());
        let query = self.search.read(cx).value().to_lowercase();
        let indices: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                (enabled(choice) && Self::visible(choice, &query)).then_some(index)
            })
            .chain(settings_index)
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.fallback_reveal_pending.set(true);
            self.settings_highlighted = settings_index == Some(self.selected);
            self.reveal_selected(cx);
            cx.notify();
        }
    }

    fn shows_no_models_row(&self, has_visible_model: bool, query: &str) -> bool {
        !self.no_search_state() && !query.is_empty() && !has_visible_model
    }

    fn reveal_selected(&self, cx: &App) {
        if self.fallback_scroll.1.get() || self.selected >= self.choices.len() {
            return;
        }
        let query = self.search.read(cx).value().to_lowercase();
        let visible: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| Self::visible(choice, &query))
            .collect();
        let no_models =
            self.shows_no_models_row(visible.iter().any(|(_, choice)| is_model(choice)), &query);
        let prefix = usize::from(self.no_provider_state())
            + usize::from(self.status.is_some() && self.status_has_row())
            + usize::from(no_models);
        let row = visible
            .iter()
            .position(|(index, _)| *index == self.selected)
            .unwrap_or(visible.len());
        self.scroll.scroll_to_item(prefix + row);
        let mut slot = 0;
        let mut pending_heading = false;
        for (index, choice) in self.choices.iter().enumerate() {
            pending_heading |= choice.heading.is_some();
            if !Self::visible(choice, &query) || !is_model(choice) {
                continue;
            }
            if pending_heading {
                slot += 1;
                pending_heading = false;
            }
            if index == self.selected {
                self.model_scroll
                    .scroll_to_item(slot, gpui::ScrollStrategy::Nearest);
                break;
            }
            slot += 1;
        }
    }

    fn dismiss_to_return_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = &self.return_focus {
            focus.focus(window, cx);
        }
        cx.emit(DismissEvent);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .choices
            .get(index)
            .filter(|choice| enabled(choice))
            .and_then(|choice| choice.target.as_ref());
        if let Some(super::ModelChoiceTarget::SignIn(route)) = target {
            let route = route.clone();
            self.dismiss_to_return_focus(window, cx);
            window.dispatch_action(Box::new(crate::settings_view::SignInProvider(route)), cx);
        } else if (self.has_settings_footer() && index == self.choices.len())
            || matches!(target, Some(super::ModelChoiceTarget::OpenSettings))
        {
            self.dismiss_to_return_focus(window, cx);
            window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
        } else if let Some(target) = target
            && let Some(handler) = &self.handler
        {
            handler(target, window, cx);
            if !matches!(target, super::ModelChoiceTarget::RefreshSelection) {
                self.dismiss_to_return_focus(window, cx);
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
