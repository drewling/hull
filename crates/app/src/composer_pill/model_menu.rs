//! The one model menu: provider-grouped rows, search and keyboard selection. Actions (refresh,
//! manage providers) are ordinary rows; the picker decides what to offer.
use crate::components::MenuStyle as _;
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT, ICON_SIZE, LABEL_SIZE, spacing};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    ScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_component::{Icon, IconName, Sizable};
use gpui_kit::TestSupportExt;

use super::{ModelChoiceListener, ModelChoiceTarget, ModelPickerChoice};

pub(super) const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
const MODEL_HEADING_INSET: f32 = 10.0;
const MODEL_HEADING_HEIGHT: f32 = 30.0;
const MODEL_ICON_SIZE: f32 = 16.0;
// Model labels align with the provider headings: heading icon, gap and inset.
const MODEL_LABEL_INDENT: f32 = 24.0;

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
    menu_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// Index of the highlighted choice; `choices.len()` means none.
    selected: usize,
    scroll: ScrollHandle,
}

impl ModelMenu {
    pub(crate) fn new(
        choices: Vec<ModelPickerChoice>,
        handler: Option<ModelChoiceListener>,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models…"));
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.select_visible(cx);
                this.reveal_selected(cx);
                cx.notify();
            }
        })
        .detach();
        let mut menu = Self {
            selected: choices.len(),
            choices,
            handler,
            search,
            menu_focus: cx.focus_handle().tab_stop(false),
            return_focus,
            scroll: ScrollHandle::new(),
        };
        menu.selected = menu.default_selection(None);
        menu.reveal_selected(cx);
        // The list is laid out one frame later, so reveal the saved model again then.
        cx.on_next_frame(window, |menu, _, cx| {
            if menu.scroll.offset().y == px(0.) {
                menu.reveal_selected(cx);
                cx.notify();
            }
        });
        // Take focus on the next frame unless the opener already moved it somewhere else.
        let (menu_focus, starting_focus) = (cx.entity().downgrade(), window.focused(cx));
        window.on_next_frame(move |window, cx| {
            if window.focused(cx) == starting_focus
                && let Some(menu) = menu_focus.upgrade()
            {
                menu.focus_handle(cx).focus(window, cx);
            }
        });
        menu
    }

    /// Replaces the contents, keeping the highlighted target when it is still selectable.
    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.choices != choices;
        let kept = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice))
            .and_then(|choice| choice.target.clone());
        self.choices = choices;
        self.selected = self.default_selection(kept.as_ref());
        self.select_visible(cx);
        if changed {
            self.reveal_selected(cx);
        }
        cx.notify();
    }

    /// The kept target, else the saved model, else the first selectable row.
    fn default_selection(&self, kept: Option<&ModelChoiceTarget>) -> usize {
        kept.and_then(|target| {
            self.choices
                .iter()
                .position(|choice| enabled(choice) && choice.target.as_ref() == Some(target))
        })
        .or_else(|| {
            self.choices
                .iter()
                .position(|choice| choice.selected && enabled(choice))
        })
        .or_else(|| self.choices.iter().position(enabled))
        .unwrap_or(self.choices.len())
    }

    fn visible(choice: &ModelPickerChoice, query: &str) -> bool {
        let matches = |text: &str| text.to_lowercase().contains(query);
        query.is_empty()
            || !choice.is_model()
            || matches(&choice.label)
            || choice.heading.as_deref().is_some_and(matches)
            || choice.route_label.as_deref().is_some_and(matches)
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_lowercase()
    }

    fn has_models(&self) -> bool {
        self.choices.iter().any(ModelPickerChoice::is_model)
    }

    /// "Manage providers…" stays pinned below the list whenever there are models to search.
    fn footer(&self) -> Option<usize> {
        let last = self.choices.len().checked_sub(1)?;
        (self.has_models() && self.choices[last].target == Some(ModelChoiceTarget::OpenSettings))
            .then_some(last)
    }

    fn shows_no_matches(&self, query: &str) -> bool {
        self.has_models()
            && !query.is_empty()
            && !self
                .choices
                .iter()
                .any(|choice| choice.is_model() && Self::visible(choice, query))
    }

    /// While searching, only a visible model may take the highlight on its own.
    fn select_visible(&mut self, cx: &App) {
        let query = self.query(cx);
        let searching = self.has_models() && !query.is_empty();
        let fits = |choice: &ModelPickerChoice| {
            enabled(choice) && Self::visible(choice, &query) && (!searching || choice.is_model())
        };
        if !self.choices.get(self.selected).is_some_and(fits) {
            self.selected = self
                .choices
                .iter()
                .position(fits)
                .unwrap_or(self.choices.len());
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let indices: Vec<_> = (0..self.choices.len())
            .filter(|&i| enabled(&self.choices[i]) && Self::visible(&self.choices[i], &query))
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.reveal_selected(cx);
            cx.notify();
        }
    }

    fn reveal_selected(&self, cx: &App) {
        if self.footer() == Some(self.selected) {
            return;
        }
        let query = self.query(cx);
        let footer = self.footer();
        let scrolled: Vec<_> = (0..self.choices.len())
            .filter(|&i| Some(i) != footer && Self::visible(&self.choices[i], &query))
            .collect();
        let Some(row) = scrolled.iter().position(|&i| i == self.selected) else {
            return;
        };
        self.scroll
            .scroll_to_item(usize::from(self.shows_no_matches(&query)) + row);
    }

    fn dismiss_to_return_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = &self.return_focus {
            focus.focus(window, cx);
        }
        cx.emit(DismissEvent);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self
            .choices
            .get(index)
            .filter(|choice| enabled(choice))
            .and_then(|choice| choice.target.clone())
        else {
            return;
        };
        match &target {
            ModelChoiceTarget::OpenSettings => {
                self.dismiss_to_return_focus(window, cx);
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            }
            ModelChoiceTarget::Refresh => {
                if let Some(handler) = &self.handler {
                    handler(&target, window, cx);
                }
            }
            _ => {
                if let Some(handler) = &self.handler {
                    handler(&target, window, cx);
                    self.dismiss_to_return_focus(window, cx);
                }
            }
        }
    }

    /// Shows the safe provider-and-ordinal label when another model has the same name.
    fn route_suffix(&self, choice: &ModelPickerChoice) -> Option<String> {
        let duplicate = choice.is_model()
            && self
                .choices
                .iter()
                .filter(|other| other.is_model() && other.label == choice.label)
                .count()
                > 1;
        choice
            .route_label
            .as_deref()
            .filter(|_| duplicate)
            .map(|route| format!(" · {route}"))
    }

    fn accessible_label(&self, choice: &ModelPickerChoice) -> String {
        match self.route_suffix(choice) {
            Some(route) => format!("{}, {}", choice.label, route.trim_start_matches(" · ")),
            None => choice.label.clone(),
        }
    }

    fn row(&self, index: usize, keyboard: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choice = &self.choices[index];
        let theme = cx.hull_theme();
        let model = choice.is_model();
        let highlighted = self.selected == index;
        let label = self.accessible_label(choice);
        let tooltip = label.clone();
        let target = choice.target.clone();
        let content = crate::components::composer_menu_row(highlighted && keyboard, cx)
            .when(choice.target == Some(ModelChoiceTarget::Refresh), |row| {
                row.debug_selector(|| "model-selection-retry".to_owned())
            })
            .gap(px(spacing::XS))
            .when(highlighted && !keyboard, |row| row.bg(theme.hover))
            .hover(|row| row.bg(theme.hover))
            .when(self.footer() == Some(index), |row| {
                row.child(
                    Icon::new(gpui_kit::assets::IconName::Settings2)
                        .size(px(ICON_SIZE))
                        .text_color(theme.text_muted),
                )
            })
            .child(
                div()
                    .id(("model-choice-label", index))
                    .when(model, |label| label.ml(px(MODEL_LABEL_INDENT)))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(choice.label.clone())
                    .managed_tooltip(move |window, cx| {
                        Tooltip::new(tooltip.clone()).build(window, cx)
                    }),
            )
            .when_some(self.route_suffix(choice), |row, suffix| {
                row.child(div().flex_none().text_color(theme.text_muted).child(suffix))
            })
            .when(model && choice.selected, |row| {
                row.child(
                    div()
                        .flex_none()
                        .debug_selector(|| "model-selected-check".to_owned())
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(ICON_SIZE))
                                .text_color(theme.text),
                        ),
                )
            })
            .when(
                choice.target == Some(ModelChoiceTarget::OpenSettings),
                |row| {
                    row.child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(ICON_SIZE))
                            .text_color(theme.text_muted)
                            .flex_shrink_0(),
                    )
                },
            );
        crate::components::menu_row_button(
            ("model-choice-action", index),
            model.then_some(choice.selected),
            label,
        )
        .disabled(!enabled(choice))
        .on_click(cx.listener(move |this, _, window, cx| {
            // Activate the row as currently displayed, never a stale index.
            let query = this.query(cx);
            if let Some(index) = this.choices.iter().position(|choice| {
                enabled(choice) && choice.target == target && Self::visible(choice, &query)
            }) {
                this.activate(index, window, cx);
            }
        }))
        .child(content)
    }

    fn keyboard_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            "up" => self.step(false, cx),
            "down" => self.step(true, cx),
            "enter" => self.activate(self.selected, window, cx),
            "space" if !self.has_models() => self.activate(self.selected, window, cx),
            "escape" => self.dismiss_to_return_focus(window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

fn enabled(choice: &ModelPickerChoice) -> bool {
    !choice.disabled && choice.target.is_some()
}

impl Focusable for ModelMenu {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.has_models() {
            self.search.focus_handle(cx)
        } else {
            self.menu_focus.clone()
        }
    }
}
impl EventEmitter<DismissEvent> for ModelMenu {}

/// Approved FigCraft provider marks, shipped unmodified. Each mark is drawn in its exported fill colour.
pub(in crate::composer_pill) fn provider_mark(
    provider: &str,
    theme: crate::theme::Theme,
) -> Option<(&'static str, gpui::Rgba)> {
    match provider {
        "OpenAI" if theme.dark => Some(("provider/openai-dark.svg", theme.text)),
        "OpenAI" => Some(("provider/openai-light.svg", theme.text)),
        "Anthropic" => Some((
            "provider/anthropic.svg",
            gpui::rgb(crate::assets::ANTHROPIC_MARK_COLOR),
        )),
        crate::model_picker::NO_PROVIDER_HEADING => Some(("icons/plug.svg", theme.text_faint)),
        _ => None,
    }
}

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search_label = format!(
            "Search models. {}",
            self.choices.get(self.selected).map_or_else(
                || "No model highlighted".to_owned(),
                |choice| format!("Highlighted: {}", self.accessible_label(choice))
            )
        );
        let keyboard = window.last_input_was_keyboard();
        let searchable = self.has_models();
        let query = self.query(cx);
        let footer = self.footer();
        let mut pending_heading = None;
        let rows: Vec<_> = (0..self.choices.len())
            .filter_map(|index| {
                let choice = &self.choices[index];
                if choice.heading.is_some() {
                    pending_heading = choice.heading.clone();
                }
                (Self::visible(choice, &query) && Some(index) != footer)
                    .then(|| (index, pending_heading.take()))
            })
            .collect();
        let no_matches = self.shows_no_matches(&query);
        let theme = cx.hull_theme();
        crate::components::composer_menu_shell("model-menu", cx)
            .when(!searchable, |menu| {
                menu.track_focus(&self.menu_focus).focusable()
            })
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .w(px(MODEL_MENU_MAX_WIDTH))
            .max_w_full()
            .min_w_0()
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    this.dismiss_to_return_focus(window, cx);
                    cx.stop_propagation();
                }),
            )
            .capture_key_down(cx.listener(|this, event, window, cx| {
                this.keyboard_key(event, window, cx);
            }))
            .when(searchable, |menu| {
                menu.child(
                    div()
                        .id("model-search-row")
                        .debug_selector(|| "model-search-row".to_owned())
                        .h(px(CONTROL_HEIGHT + 1.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            crate::components::search_input(Input::new(&self.search), cx)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .small()
                                .gap(px(spacing::ICON_GAP))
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
                    .when(no_matches, |list| list.child(self.no_matches(cx)))
                    .children(rows.into_iter().map(|(index, heading)| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .when_some(heading, |group, heading| {
                                group.child(provider_heading(heading, cx))
                            })
                            .child(self.row(index, keyboard, cx))
                    })),
            )
            .when_some(footer, |menu, index| {
                menu.child(
                    div()
                        .id("model-menu-divider")
                        .flex_shrink_0()
                        .h(px(1.))
                        .w_full()
                        .bg(theme.border),
                )
                .child(
                    div()
                        .id("model-settings")
                        .flex_shrink_0()
                        .child(self.row(index, keyboard, cx)),
                )
            })
    }
}

impl ModelMenu {
    /// Says what was searched for and offers the one way out.
    fn no_matches(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let message = format!("No models match “{}”", self.search.read(cx).value());
        div()
            .id("model-no-matches")
            .role(gpui::Role::Status)
            .aria_label(message.clone())
            .flex()
            .flex_col()
            .text_size(px(crate::theme::BODY_SIZE))
            .child(
                div()
                    .h(px(CONTROL_HEIGHT))
                    .px(px(spacing::XS))
                    .flex()
                    .items_center()
                    .child(div().min_w_0().truncate().child(message)),
            )
            .child(
                crate::components::variant_button(
                    "model-search-clear",
                    crate::components::ActionVariant::Quiet,
                )
                .accessibility_label("Clear search")
                .w_full()
                .h(px(CONTROL_HEIGHT))
                .menu_row_style()
                .child(div().w_full().child("Clear search"))
                .text_color(cx.hull_theme().accent)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.search
                        .update(cx, |search, cx| search.set_value("", window, cx));
                })),
            )
            .test_support()
    }
}

fn provider_heading(heading: String, cx: &App) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .h(px(MODEL_HEADING_HEIGHT))
        .flex()
        .items_end()
        .gap(px(6.))
        .pb(px(spacing::XXS))
        .pl(px(MODEL_HEADING_INSET))
        .child(div().size(px(MODEL_ICON_SIZE)).flex_shrink_0().children(
            provider_mark(&heading, theme).map(|(path, color)| {
                gpui::svg()
                    .path(path)
                    .size(px(MODEL_ICON_SIZE))
                    .text_color(color)
            }),
        ))
        .text_size(px(LABEL_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(heading)
}

#[cfg(test)]
mod tests;
