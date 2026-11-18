//! Anchored model list with informational text outside its keyboard selection.
const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
// Cleaned FigCraft picker: 3px inside the 1px border, 28px rows on a 30px pitch, names inset 28px
// (32px from the menu edge), 10px right inset, 18px tags; headings sit at 10px, with a 16px provider mark and a 6px gap when the provider has one.
const MODEL_MENU_PADDING: f32 = 3.0;
const MODEL_ROW_HEIGHT: f32 = 28.0;
const MODEL_ROW_GAP: f32 = 2.0;
const MODEL_ROW_INSET_LEFT: f32 = 28.0;
const MODEL_ROW_INSET_RIGHT: f32 = 10.0;
const MODEL_HEADING_INSET: f32 = 10.0;
const MODEL_HEADING_HEIGHT: f32 = 32.0;
const MODEL_TAG_HEIGHT: f32 = 18.0;
const MODEL_TAG_PADDING: f32 = 6.0;
const MODEL_ICON_SIZE: f32 = 16.0;
const MODEL_SKELETON_WIDTHS: [f32; 3] = [150.0, 104.0, 128.0];
const MODEL_SKELETON_HEIGHT: f32 = 10.0;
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
use crate::theme::{LABEL_SIZE, META_SIZE, spacing};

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
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models…"));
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

    /// " · route-a" when another listed model has the same name, so duplicates can be told apart.
    fn route_suffix(&self, index: usize) -> Option<String> {
        let choice = self.choices.get(index)?;
        if !is_model(choice) {
            return None;
        }
        let duplicate = self
            .choices
            .iter()
            .filter(|other| is_model(other) && other.label == choice.label)
            .count()
            > 1;
        let route = choice_route_id(choice)?;
        duplicate.then(|| format!(" · {route}"))
    }

    fn row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if matches!(choice.target, Some(super::ModelChoiceTarget::Retry)) {
            return self.retry_row(index, choice, cx).into_any_element();
        }
        let theme = cx.hull_theme();
        let highlighted = self.selected == index;
        let label = choice.label.clone();
        // The frame shows only the name and its tags; the rest of what is known is in the tooltip.
        let tooltip = choice_accessible_label(choice);
        div()
            .h(px(MODEL_ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .pl(px(MODEL_ROW_INSET_LEFT))
            .pr(px(MODEL_ROW_INSET_RIGHT))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .text_size(px(crate::theme::BODY_SIZE))
            .text_color(theme.text)
            .when(highlighted, |row| row.bg(theme.hover))
            .hover(|row| row.bg(theme.hover))
            .when(highlighted && keyboard, |row| {
                row.shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(0.), theme.focus.into())
                        .spread_radius(px(spacing::XXXS))
                        .inset(),
                ])
            })
            .child(
                div()
                    .id(("model-choice-label", index))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(label)
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
            )
            // Two routes can offer the same model name; the route identifier tells them apart and is
            // never truncated away, so it sits beside the name instead of inside it.
            .when_some(self.route_suffix(index), |row, suffix| {
                row.child(div().flex_none().text_color(theme.text_muted).child(suffix))
            })
            .children(choice.tags.iter().map(|tag| {
                div()
                    .h(px(MODEL_TAG_HEIGHT))
                    .flex_none()
                    .px(px(MODEL_TAG_PADDING))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(spacing::XXS))
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(tag.label())
            }))
            .into_any_element()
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

/// "Checking providers…" with the shared spinner and three placeholder lines while the lists load.
fn loading_status(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id("model-session-status")
        .role(gpui::Role::Status)
        .aria_label("Checking providers…")
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .px(px(spacing::XS))
        .py(px(spacing::XS))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(MODEL_TAG_PADDING))
                .text_size(px(LABEL_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(crate::hull_spinner::hull_spinner(
                    MODEL_ICON_SIZE,
                    false,
                    cx,
                ))
                .child("Checking providers…"),
        )
        .children(MODEL_SKELETON_WIDTHS.map(|width| {
            div()
                .h(px(MODEL_SKELETON_HEIGHT))
                .w(px(width))
                .rounded(px(spacing::XXS))
                .bg(theme.hover)
        }))
        .test_support()
}

/// The configured route a model row runs on, when it has one.
fn choice_route_id(choice: &ModelPickerChoice) -> Option<&str> {
    match &choice.target {
        Some(super::ModelChoiceTarget::Configured(hull_core::SeatModelTarget::Explicit(route))) => {
            Some(route.route_id.as_str())
        }
        Some(super::ModelChoiceTarget::Catalog { source_route, .. }) => Some(source_route.as_str()),
        _ => None,
    }
}

fn choice_accessible_label(choice: &ModelPickerChoice) -> String {
    let mut label = if choice.selected && !enabled(choice) {
        format!("{} · Saved", choice.label)
    } else {
        choice.label.clone()
    };
    for tag in &choice.tags {
        label.push_str(", ");
        label.push_str(tag.spoken());
    }
    let route = choice_route_id(choice);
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

/// Approved FigCraft provider marks, shipped unmodified. Each mark is drawn in its exported fill colour.
fn provider_mark(provider: &str, dark: bool) -> Option<(&'static str, u32)> {
    match provider {
        "OpenAI" if dark => Some(("provider/openai-dark.svg", 0xECECEF)),
        "OpenAI" => Some(("provider/openai-light.svg", 0x18181B)),
        "Anthropic" => Some(("provider/anthropic.svg", 0xD97757)),
        _ => None,
    }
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
        let keyboard = window.last_input_was_keyboard();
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
            .child(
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
                                .child(
                                    self.item(index, choice, cx)
                                        .child(self.row(index, choice, keyboard, cx)),
                                )
                        })
                    }))
                    .child(
                        div()
                            .id("model-settings")
                            .role(gpui::Role::MenuItem)
                            .aria_label("Manage providers")
                            .h(px(MODEL_ROW_HEIGHT))
                            .mt(px(MODEL_ROW_GAP))
                            .flex()
                            .items_center()
                            .gap(px(MODEL_TAG_PADDING))
                            .pl(px(spacing::XS))
                            .pr(px(MODEL_ROW_INSET_RIGHT))
                            .rounded(px(crate::theme::CONTROL_RADIUS))
                            .text_size(px(crate::theme::BODY_SIZE))
                            .when(self.selected == settings_index, |row| {
                                row.bg(cx.hull_theme().hover)
                            })
                            .hover(|row| row.bg(cx.hull_theme().hover))
                            .cursor_pointer()
                            .child(Icon::new(IconName::Settings).size(px(MODEL_ICON_SIZE)))
                            .child("Manage providers…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(settings_index, window, cx);
                            }))
                            .test_support(),
                    ),
            )
    }
}
