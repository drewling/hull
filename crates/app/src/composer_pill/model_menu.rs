//! The one model menu: provider-grouped rows, search and keyboard selection. Actions (refresh,
//! manage providers) are ordinary rows; the picker decides what to offer.
use crate::components::MenuStyle as _;
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT, LABEL_SIZE, spacing};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ListAlignment, ListState, Render, Window, div, list, prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable};
use gpui_kit::TestSupportExt;

use super::{ModelChoiceListener, ModelChoiceTarget, ModelPickerChoice};

pub(super) const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
const MODEL_HEADING_INSET: f32 = 10.0;
const MODEL_HEADING_HEIGHT: f32 = 30.0;
/// The list never grows past this, so the menu keeps one size while models load.
const MODEL_RESULTS_MAX_HEIGHT: f32 = 340.0;
// Model labels align with the provider headings: heading icon, gap and inset.
const MODEL_LABEL_INDENT: f32 = 24.0;
const MODEL_SUFFIX_MAX_WIDTH: f32 = 88.0;

/// One scrollable entry: the empty-search message, or a model row with the heading it opens.
#[derive(Clone, PartialEq)]
enum Item {
    NoMatches,
    Row {
        index: usize,
        heading: Option<String>,
    },
}

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    /// Lowercase search text and disambiguating details per choice, built once per `choices`.
    keys: Vec<String>,
    suffixes: Vec<Option<(String, String)>>,
    /// The lowercase search box text the items were filtered with.
    query: String,
    items: Vec<Item>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
    menu_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// Index of the highlighted choice; `choices.len()` means none.
    selected: usize,
    list: ListState,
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
                this.refilter(cx);
                this.select_visible();
                this.reveal_selected();
                cx.notify();
            }
        })
        .detach();
        let mut menu = Self {
            selected: choices.len(),
            keys: Vec::new(),
            suffixes: Vec::new(),
            query: String::new(),
            items: Vec::new(),
            choices,
            handler,
            search,
            menu_focus: cx.focus_handle().tab_stop(false),
            return_focus,
            list: ListState::new(0, ListAlignment::Top, px(CONTROL_HEIGHT * 4.)),
        };
        menu.index_choices();
        menu.refilter(cx);
        menu.selected = menu.default_selection(None);
        menu.reveal_selected();
        // The list is laid out one frame later, so reveal the saved model again then.
        cx.on_next_frame(window, |menu, _, cx| {
            let top = menu.list.logical_scroll_top();
            if top.item_ix == 0 && top.offset_in_item == px(0.) {
                menu.reveal_selected();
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
        if changed {
            self.index_choices();
            self.refilter(cx);
        }
        self.selected = self.default_selection(kept.as_ref());
        self.select_visible();
        if changed {
            self.reveal_selected();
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

    /// Builds the search keys and duplicate-name details once for the current choices.
    fn index_choices(&mut self) {
        let mut names: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut routes: std::collections::HashMap<(&str, Option<&str>), usize> =
            std::collections::HashMap::new();
        for choice in self.choices.iter().filter(|choice| choice.is_model()) {
            *names.entry(&choice.label).or_default() += 1;
            *routes
                .entry((&choice.label, choice.route_label.as_deref()))
                .or_default() += 1;
        }
        let mut duplicate_index = std::collections::HashMap::new();
        self.suffixes = self
            .choices
            .iter()
            .map(|choice| {
                if !choice.is_model() || names[choice.label.as_str()] == 1 {
                    return None;
                }
                let route = choice.route_label.as_deref();
                if routes[&(choice.label.as_str(), route)] > 1 {
                    let index = duplicate_index
                        .entry((choice.label.as_str(), route))
                        .and_modify(|index| *index += 1)
                        .or_insert(1);
                    let full = match (route, choice.model_id.as_deref()) {
                        (Some(route), Some(model)) => format!("{route}, {model}"),
                        (_, Some(model)) => model.to_owned(),
                        (Some(route), None) => route.to_owned(),
                        (None, None) => return None,
                    };
                    Some((format!(" · {index}"), full))
                } else {
                    route.map(|route| (format!(" · {route}"), route.to_owned()))
                }
            })
            .collect();
        self.keys = self
            .choices
            .iter()
            .map(|choice| {
                format!(
                    "{}\n{}\n{}",
                    choice.label,
                    choice.heading.as_deref().unwrap_or_default(),
                    choice.route_label.as_deref().unwrap_or_default()
                )
                .to_lowercase()
            })
            .collect();
    }

    fn visible(&self, index: usize) -> bool {
        self.query.is_empty()
            || !self.choices[index].is_model()
            || self.keys[index].contains(&self.query)
    }

    /// Re-reads the search box and rebuilds the scrollable entries when they changed.
    fn refilter(&mut self, cx: &App) {
        self.query = self.search.read(cx).value().to_lowercase();
        let footer = self.footer();
        let mut pending_heading = None;
        let mut items = Vec::new();
        for (index, choice) in self.choices.iter().enumerate() {
            if choice.heading.is_some() {
                pending_heading = choice.heading.clone();
            }
            if self.visible(index) && Some(index) != footer {
                items.push(Item::Row {
                    index,
                    heading: pending_heading.take(),
                });
            }
        }
        if self.shows_no_matches() {
            items.insert(0, Item::NoMatches);
        }
        if items != self.items {
            self.list
                .reset_with_uniform_height(items.len(), px(CONTROL_HEIGHT));
            self.items = items;
        }
    }

    /// Every entry has a fixed height, so the list's size is known without measuring it.
    fn content_height(&self) -> f32 {
        self.items
            .iter()
            .map(|item| match item {
                Item::NoMatches => CONTROL_HEIGHT * 2.,
                Item::Row { heading, .. } => {
                    CONTROL_HEIGHT + heading.as_ref().map_or(0., |_| MODEL_HEADING_HEIGHT)
                }
            })
            .sum()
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

    fn shows_no_matches(&self) -> bool {
        self.has_models()
            && !self.query.is_empty()
            && !(0..self.choices.len())
                .any(|index| self.choices[index].is_model() && self.visible(index))
    }

    /// While searching, only a visible model may take the highlight on its own.
    fn select_visible(&mut self) {
        let searching = self.has_models() && !self.query.is_empty();
        let fits = |index: usize| {
            enabled(&self.choices[index])
                && self.visible(index)
                && (!searching || self.choices[index].is_model())
        };
        if self.selected >= self.choices.len() || !fits(self.selected) {
            self.selected = (0..self.choices.len())
                .find(|&index| fits(index))
                .unwrap_or(self.choices.len());
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let indices: Vec<_> = (0..self.choices.len())
            .filter(|&i| enabled(&self.choices[i]) && self.visible(i))
            .collect();
        let current = indices.iter().position(|index| *index == self.selected);
        if let Some(next) = crate::list_nav::step_wrapping(current, indices.len(), forward) {
            self.selected = indices[next];
            self.reveal_selected();
            cx.notify();
        }
    }

    fn reveal_selected(&self) {
        if let Some(position) = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Row { index, .. } if *index == self.selected))
        {
            self.list.scroll_to_reveal_item(position);
        }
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
                window.dispatch_action(Box::new(crate::seat_view::OpenProviderSettings), cx);
            }
            ModelChoiceTarget::ManageDiscovered { route, model } => {
                self.dismiss_to_return_focus(window, cx);
                window.dispatch_action(
                    Box::new(crate::seat_view::OpenProviderModelSettings {
                        route: route.clone(),
                        model: model.clone(),
                    }),
                    cx,
                );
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

    fn route_suffix(&self, index: usize) -> Option<String> {
        self.suffixes
            .get(index)
            .and_then(|suffix| suffix.as_ref().map(|(shown, _)| shown.clone()))
    }

    fn accessible_label(&self, index: usize) -> String {
        let choice = &self.choices[index];
        match self.suffixes.get(index).and_then(Option::as_ref) {
            Some((_, detail)) => format!("{}, {detail}", choice.label),
            None => choice.label.clone(),
        }
    }

    fn row(&self, index: usize, keyboard: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choice = &self.choices[index];
        let theme = cx.hull_theme();
        let model = choice.is_model();
        let highlighted = self.selected == index;
        let label = self.accessible_label(index);
        let tooltip = label.clone();
        let target = choice.target.clone();
        let content = crate::components::composer_menu_row(highlighted && keyboard, cx)
            .when(choice.target == Some(ModelChoiceTarget::Refresh), |row| {
                row.debug_selector(|| "model-selection-retry".to_owned())
            })
            .when(model, |row| {
                row.debug_selector(move || format!("model-choice-row-{index}"))
            })
            .gap(px(spacing::XS))
            .id(("model-choice-hover", index))
            .when(highlighted && !keyboard, |row| row.bg(theme.hover))
            // The pointer moves the highlight itself, so the row shown, the row Enter activates
            // and the row clicked are always the same one, however fast the pointer sweeps.
            .when(enabled(choice), |row| {
                row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.selected != index {
                        this.selected = index;
                        cx.notify();
                    }
                }))
            })
            .when(self.footer() == Some(index), |row| {
                row.child(
                    Icon::new(gpui_kit::assets::IconName::Settings2).text_color(theme.text_muted),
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
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
            )
            .when_some(self.route_suffix(index), |row, suffix| {
                row.child(
                    div()
                        .flex_none()
                        .max_w(px(MODEL_SUFFIX_MAX_WIDTH))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_color(theme.text_muted)
                        .child(suffix),
                )
            })
            .when(model && choice.selected, |row| {
                row.child(
                    div()
                        .flex_none()
                        .debug_selector(|| "model-selected-check".to_owned())
                        .child(Icon::new(IconName::Check).text_color(theme.text)),
                )
            })
            .when(
                matches!(
                    choice.target,
                    Some(
                        ModelChoiceTarget::OpenSettings
                            | ModelChoiceTarget::ManageDiscovered { .. }
                    )
                ),
                |row| {
                    row.child(
                        Icon::new(IconName::ChevronRight)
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
            this.refilter(cx);
            if let Some(index) = (0..this.choices.len()).find(|&index| {
                let choice = &this.choices[index];
                enabled(choice) && choice.target == target && this.visible(index)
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
                |_| format!("Highlighted: {}", self.accessible_label(self.selected))
            )
        );
        let keyboard = window.last_input_was_keyboard();
        let searchable = self.has_models();
        let footer = self.footer();
        let theme = cx.hull_theme();
        let results_height = self
            .content_height()
            .min(MODEL_RESULTS_MAX_HEIGHT)
            .min(f32::from(window.viewport_size().height) / 2.);
        crate::components::composer_menu_shell("model-menu", window, cx)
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
                    .h(px(results_height))
                    .child(
                        list(
                            self.list.clone(),
                            cx.processor(move |this, ix: usize, _, cx| {
                                this.item(ix, keyboard, cx).into_any_element()
                            }),
                        )
                        .size_full(),
                    ),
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
    fn item(&self, ix: usize, keyboard: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (index, heading) = match &self.items[ix] {
            Item::NoMatches => return self.no_matches(cx).into_any_element(),
            Item::Row { index, heading } => (*index, heading.clone()),
        };
        // A list item sizes to its content unless told otherwise; the row highlight spans the menu.
        div()
            .w_full()
            .flex()
            .flex_col()
            .when_some(heading, |group, heading| {
                group.child(provider_heading(heading, cx))
            })
            .child(self.row(index, keyboard, cx))
            .into_any_element()
    }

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
                gpui_component::button::Button::new("model-search-clear")
                    .ghost()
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
        .child(
            div()
                .size(px(crate::theme::ICON_SIZE))
                .flex_shrink_0()
                .children(provider_mark(&heading, theme).map(|(path, color)| {
                    gpui::svg()
                        .path(path)
                        .size(px(crate::theme::ICON_SIZE))
                        .text_color(color)
                })),
        )
        .text_size(px(LABEL_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(heading)
}

#[cfg(test)]
mod tests;
