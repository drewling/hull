//! The one model menu: provider-grouped rows, a status line, search and keyboard selection.
//! Actions (refresh, manage providers) are ordinary rows; the picker decides what to offer.
use crate::theme::{
    ActiveHullTheme as _, CONTROL_HEIGHT, ICON_SIZE, LABEL_SIZE, META_SIZE, spacing,
};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    ScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_component::{ElementExt as _, Icon, IconName, Sizable, ThemeStyled as _};
use gpui_kit::TestSupportExt;

use super::{ModelChoiceListener, ModelChoiceTarget, ModelMenuNotice, ModelPickerChoice, ModelTag};

pub(super) const MODEL_MENU_MAX_WIDTH: f32 = 280.0;
const MODEL_ROW_GAP: f32 = 2.0;
const MODEL_HEADING_INSET: f32 = 10.0;
const MODEL_HEADING_HEIGHT: f32 = 30.0;
const MODEL_TAG_HEIGHT: f32 = 18.0;
const MODEL_TAG_PADDING: f32 = 6.0;
const MODEL_ICON_SIZE: f32 = 16.0;
// Model labels align with the provider headings: heading icon, gap and inset.
const MODEL_LABEL_INDENT: f32 = 24.0;

type FallbackScroll = (ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>);

pub(crate) struct ModelMenu {
    choices: Vec<ModelPickerChoice>,
    status: Option<ModelMenuNotice>,
    handler: Option<ModelChoiceListener>,
    search: Entity<InputState>,
    menu_focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// Dropped from a Select: a check marks the chosen row, and the list scrolls to it once laid out.
    as_select: bool,
    /// Index of the highlighted choice; `choices.len()` means none.
    selected: usize,
    scroll: ScrollHandle,
    pub(crate) fallback_scroll: FallbackScroll,
    fallback_reveal_pending: std::rc::Rc<std::cell::Cell<bool>>,
    was_fallback: bool,
    initial_reveal_pending: bool,
}

impl ModelMenu {
    pub(crate) fn new(
        (choices, status): (Vec<ModelPickerChoice>, Option<ModelMenuNotice>),
        as_select: bool,
        handler: Option<ModelChoiceListener>,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models…"));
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
        let mut menu = Self {
            selected: choices.len(),
            as_select,
            choices,
            status,
            handler,
            search,
            menu_focus: cx.focus_handle().tab_stop(false),
            return_focus,
            scroll: ScrollHandle::new(),
            fallback_scroll: Default::default(),
            fallback_reveal_pending: Default::default(),
            was_fallback: false,
            initial_reveal_pending: as_select,
        };
        menu.selected = menu.default_selection(None);
        menu.reveal_selected(cx);
        // Take focus on the next frame unless the opener already moved it somewhere else.
        let (menu_focus, starting_focus) = (cx.entity().downgrade(), window.focused(cx));
        window.on_next_frame(move |window, cx| {
            if window.focused(cx) == starting_focus
                && let Some(menu) = menu_focus.upgrade()
            {
                menu.focus_handle(cx).focus(window, cx);
            }
        });
        if as_select {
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

    /// Replaces the contents, keeping the highlighted target when it is still selectable.
    pub(crate) fn update_contents(
        &mut self,
        choices: Vec<ModelPickerChoice>,
        status: Option<ModelMenuNotice>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.choices != choices || self.status != status;
        let previous = self.selected;
        let kept = self
            .choices
            .get(self.selected)
            .filter(|choice| enabled(choice))
            .and_then(|choice| choice.target.clone());
        self.choices = choices;
        self.status = status;
        self.selected = self.default_selection(kept.as_ref());
        self.select_visible(cx);
        if changed {
            if self.fallback_scroll.1.get() && self.selected != previous {
                self.fallback_reveal_pending.set(true);
            }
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
            self.fallback_reveal_pending.set(true);
            self.reveal_selected(cx);
            cx.notify();
        }
    }

    fn reveal_selected(&self, cx: &App) {
        if self.fallback_scroll.1.get() || self.footer() == Some(self.selected) {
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
        let prefix =
            usize::from(self.status.is_some()) + usize::from(self.shows_no_matches(&query));
        self.scroll.scroll_to_item(prefix + row);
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
        let mut label = if choice.selected && !enabled(choice) {
            format!("{} · Saved", choice.label)
        } else {
            choice.label.clone()
        };
        for tag in &choice.tags {
            label.push_str(", ");
            label.push_str(tag.spoken());
        }
        if let Some(route) = self.route_suffix(choice) {
            label.push_str(", ");
            label.push_str(route.trim_start_matches(" · "));
        }
        if let Some(reason) = &choice.disabled_reason {
            label.push_str(", ");
            label.push_str(reason);
        }
        label
    }

    fn row(&self, index: usize, keyboard: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choice = &self.choices[index];
        let theme = cx.hull_theme();
        let model = choice.is_model();
        let settings = choice.target == Some(ModelChoiceTarget::OpenSettings);
        let highlighted = self.selected == index;
        let label = self.accessible_label(choice);
        let tooltip = label.clone();
        let target = choice.target.clone();
        let content = crate::components::composer_menu_row(highlighted && keyboard, cx)
            .when(choice.target == Some(ModelChoiceTarget::Refresh), |row| {
                row.debug_selector(|| "model-selection-retry".to_owned())
            })
            .h_auto()
            .min_h(px(CONTROL_HEIGHT))
            .gap(px(spacing::XS))
            .when(choice.selected && !self.as_select, |row| {
                row.bg(theme.selected)
            })
            .when(
                highlighted && !keyboard && !(choice.selected && !self.as_select),
                |row| row.bg(theme.hover),
            )
            .hover(|row| {
                row.bg(if choice.selected && !self.as_select {
                    theme.selected
                } else {
                    theme.hover
                })
            })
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
                    .py(px(spacing::XXS))
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(choice.label.clone()),
                    )
                    .when_some(choice.disabled_reason.clone(), |col, reason| {
                        col.child(
                            div()
                                .whitespace_normal()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_faint)
                                .child(reason),
                        )
                    })
                    .managed_tooltip(move |window, cx| {
                        Tooltip::new(tooltip.clone()).build(window, cx)
                    }),
            )
            .when_some(self.route_suffix(choice), |row, suffix| {
                row.child(div().flex_none().text_color(theme.text_muted).child(suffix))
            })
            .children(choice.tags.iter().map(|tag| model_tag(*tag, cx)))
            .when(choice.selected && self.as_select, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .size(px(ICON_SIZE))
                        .text_color(theme.text)
                        .flex_shrink_0(),
                )
            })
            .when(settings, |row| {
                row.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(ICON_SIZE))
                        .text_color(theme.text_muted)
                        .flex_shrink_0(),
                )
            });
        gpui_kit::base::Button::new(("model-choice-action", index))
            .role(if model {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(model, |item| item.aria_toggled(choice.selected.into()))
            .accessibility_label(label)
            .disabled(!enabled(choice))
            .focusable(false)
            .tab_stop(false)
            .w_full()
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

fn model_tag(tag: ModelTag, cx: &App) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .h(px(MODEL_TAG_HEIGHT))
        .flex_none()
        .px(px(MODEL_TAG_PADDING))
        .flex()
        .items_center()
        .when(tag == ModelTag::Pending, |badge| badge.bg(theme.surface))
        .when(tag != ModelTag::Pending, |badge| {
            badge.border_1().border_color(theme.border)
        })
        .rounded(px(spacing::XXS))
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child(tag.label())
}

/// The one status line: a spinner while checking, muted text, or an error in error colour.
fn status_line(notice: &ModelMenuNotice, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let (text, icon, color) = match notice {
        ModelMenuNotice::Text(text) => (text, None, theme.text_muted),
        ModelMenuNotice::Busy(text) => (
            text,
            Some(crate::hull_spinner::hull_spinner(MODEL_ICON_SIZE, true, cx)),
            theme.text_muted,
        ),
        ModelMenuNotice::Error(text) => (
            text,
            Some(
                Icon::new(IconName::TriangleAlert)
                    .size(px(MODEL_ICON_SIZE))
                    .text_color(theme.status_error)
                    .into_any_element(),
            ),
            theme.status_error,
        ),
    };
    div()
        .id("model-menu-status")
        .role(gpui::Role::Status)
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap(px(spacing::XS))
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(color)
        .when(matches!(notice, ModelMenuNotice::Error(_)), |line| {
            line.font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .children(icon)
        .child(div().min_w_0().whitespace_normal().child(text.clone()))
        .test_support()
}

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
        let fallback = self.fallback_scroll.1.get();
        if fallback && !self.was_fallback {
            self.fallback_reveal_pending.set(true);
        }
        self.was_fallback = fallback;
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
        crate::components::composer_menu_shell("model-menu", window, cx)
            .map(|menu| crate::components::popup_fallback_scroll(menu, &self.fallback_scroll))
            .when(!searchable, |menu| {
                menu.track_focus(&self.menu_focus).focusable()
            })
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .w(px(MODEL_MENU_MAX_WIDTH))
            .max_w_full()
            .min_w_0()
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, _| {
                    if this.initial_reveal_pending
                        && crate::components::wheel_moved_scroll(
                            &this.scroll,
                            &this.fallback_scroll,
                            event,
                            window,
                        )
                    {
                        this.initial_reveal_pending = false;
                    }
                }),
            )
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
                    .when(fallback, |list| list.flex_none())
                    .when(!fallback, |list| {
                        list.overflow_y_scroll().track_scroll(&self.scroll)
                    })
                    .children(self.status.as_ref().map(|status| status_line(status, cx)))
                    .when(no_matches, |list| list.child(self.no_matches(cx)))
                    .children(rows.into_iter().map(|(index, heading)| {
                        let (scroll, active) = self.fallback_scroll.clone();
                        div()
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .when_some(heading, |group, heading| {
                                group.child(provider_heading(heading, cx))
                            })
                            .child(
                                div()
                                    .id(("model-reveal", index))
                                    .on_prepaint(crate::components::reveal_keyboard_highlight(
                                        scroll,
                                        active,
                                        self.selected == index,
                                        self.fallback_reveal_pending.clone(),
                                    ))
                                    .child(self.row(index, keyboard, cx)),
                            )
                    })),
            )
            .when_some(footer, |menu, index| {
                let (scroll, active) = self.fallback_scroll.clone();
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
                        .on_prepaint(crate::components::reveal_keyboard_highlight(
                            scroll,
                            active,
                            self.selected == index,
                            self.fallback_reveal_pending.clone(),
                        ))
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
            .gap(px(MODEL_ROW_GAP))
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
                .menu_row_style(cx)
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
        .gap(px(MODEL_TAG_PADDING))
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
