//! Model rows of the picker: the row and its tags, the removed or retry rows, and the labels they expose.

use crate::theme::ActiveHullTheme as _;
use gpui::{App, Context, IntoElement, div, prelude::*, px};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{Icon, IconName, ThemeStyled as _, tooltip::Tooltip};
use gpui_kit::TestSupportExt;

use super::{
    MODEL_ACTION_ICON_SIZE, MODEL_HEADING_INSET, MODEL_ICON_SIZE, MODEL_NOT_CONNECTED_HEIGHT,
    MODEL_NOT_CONNECTED_LABEL_SIZE, MODEL_TAG_HEIGHT, MODEL_TAG_PADDING, ModelMenu, enabled,
    is_model,
};
use crate::composer_pill::{
    ModelChoiceTarget, ModelPickerChoice, ModelPickerChoiceStyle, ModelTag,
};
use crate::theme::{CONTROL_HEIGHT, CONTROL_HEIGHT_SM, LABEL_SIZE, META_SIZE, spacing};

const MODEL_LOOKUP_RETRY_WIDTH: f32 = 72.0;
const MODEL_LABEL_INDENT: f32 = 24.0;

impl ModelMenu {
    pub(super) fn item(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        cx: &Context<Self>,
    ) -> gpui_kit::base::Button {
        let model_choice = is_model(choice);
        let target = choice.target.clone();
        gpui_kit::base::Button::new(("model-choice-action", index))
            .role(if model_choice {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(model_choice, |item| {
                item.aria_toggled(choice.selected.into())
            })
            .accessibility_label(choice_accessible_label(
                choice,
                self.route_suffix(index).as_deref(),
            ))
            .disabled(!enabled(choice))
            .focusable(false)
            .tab_stop(false)
            .w_full()
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(target) = target.as_ref() else {
                    return;
                };
                let query = this.search.read(cx).value().to_lowercase();
                let Some(index) = this.choices.iter().position(|choice| {
                    enabled(choice)
                        && choice.target.as_ref() == Some(target)
                        && Self::visible(choice, &query)
                }) else {
                    return;
                };
                this.activate(index, window, cx);
            }))
    }

    /// Shows the safe provider-and-ordinal label when another listed model has the same name.
    pub(super) fn route_suffix(&self, index: usize) -> Option<String> {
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
        let route_label = choice.route_label.as_deref()?;
        duplicate.then(|| format!(" · {route_label}"))
    }

    pub(super) fn row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if matches!(choice.target, Some(ModelChoiceTarget::RefreshSelection)) {
            return self.retry_row(index, choice, keyboard, cx);
        }
        let theme = cx.hull_theme();
        let settings_action = matches!(choice.target, Some(ModelChoiceTarget::OpenSettings));
        let highlighted = self.selected == index && (!settings_action || keyboard);
        let route_suffix = self.route_suffix(index);
        let tooltip = choice_accessible_label(choice, route_suffix.as_deref());
        let heading = self.choices.get(..=index).and_then(|choices| {
            choices
                .iter()
                .rev()
                .find_map(|choice| choice.heading.as_deref())
        });
        let ordinal = route_suffix
            .as_deref()
            .and_then(|suffix| suffix.strip_prefix(" · OpenAI-compatible "))
            .filter(|ordinal| {
                heading == Some("OpenAI-compatible")
                    && !ordinal.is_empty()
                    && ordinal.bytes().all(|byte| byte.is_ascii_digit())
            });
        let label = ordinal.map_or_else(
            || choice.label.clone(),
            |ordinal| format!("{} · {ordinal}", choice.label),
        );
        let suffix = if ordinal.is_some() {
            None
        } else {
            route_suffix
        };
        crate::components::composer_menu_row(highlighted && keyboard, cx)
            .gap(px(spacing::XS))
            .when(choice.selected && self.show_settings, |row| {
                row.bg(theme.selected)
            })
            .when(
                (!choice.selected || !self.show_settings)
                    && highlighted
                    && !(settings_action && keyboard),
                |row| row.bg(theme.hover),
            )
            .hover(|row| {
                row.bg(if choice.selected && self.show_settings {
                    theme.selected
                } else {
                    theme.hover
                })
            })
            .child(model_choice_label(index, label, tooltip, !settings_action))
            .when_some(suffix, |row, suffix| {
                row.child(div().flex_none().text_color(theme.text_muted).child(suffix))
            })
            .children(choice.tags.iter().map(|tag| model_tag(tag, cx)))
            .when(choice.selected && !self.show_settings, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .size(px(MODEL_ACTION_ICON_SIZE))
                        .text_color(theme.text)
                        .flex_shrink_0(),
                )
            })
            .when(settings_action, |row| {
                row.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(MODEL_ACTION_ICON_SIZE))
                        .text_color(theme.text_muted)
                        .flex_shrink_0(),
                )
            })
            .into_any_element()
    }

    pub(super) fn retry_row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        match choice.style {
            ModelPickerChoiceStyle::InlineRetry => {
                self.inline_retry_row(index, choice, keyboard, cx)
            }
            ModelPickerChoiceStyle::StandaloneAction | ModelPickerChoiceStyle::Standard => {
                self.action_retry_row(index, choice, keyboard, cx)
            }
        }
    }

    fn action_retry_row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let highlighted = self.selected == index;
        let row = div()
            .id(("model-choice", index))
            .h(px(CONTROL_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .menu_row_style(cx)
            .text_size(px(META_SIZE))
            .text_color(theme.text)
            .map(|row| retry_row_paint(row, highlighted, keyboard, cx));
        match choice.style {
            ModelPickerChoiceStyle::StandaloneAction => row
                .child(
                    div()
                        .id(("model-retry", index))
                        .debug_selector(|| "model-selection-retry".to_owned())
                        .when(
                            matches!(
                                self.status,
                                Some(super::ModelMenuNotice::SelectionUnavailableNoRoutes)
                            ),
                            |pill| {
                                pill.w(px(MODEL_LOOKUP_RETRY_WIDTH))
                                    .h(px(CONTROL_HEIGHT_SM))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(CONTROL_HEIGHT / 2.))
                                    .bg(theme.accent)
                                    .text_color(theme.on_accent)
                            },
                        )
                        .child(choice.label.clone()),
                )
                .into_any_element(),
            ModelPickerChoiceStyle::Standard => row.child(choice.label.clone()).into_any_element(),
            ModelPickerChoiceStyle::InlineRetry => {
                self.inline_retry_row(index, choice, keyboard, cx)
            }
        }
    }

    fn inline_retry_row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let highlighted = self.selected == index;
        div()
            .min_h(px(CONTROL_HEIGHT))
            .w_full()
            .flex()
            .items_start()
            .gap(px(spacing::XS))
            .py(px(spacing::XS))
            .menu_row_style(cx)
            .text_size(px(META_SIZE))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.status_error)
            .map(|row| retry_row_paint(row, highlighted, keyboard, cx))
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(MODEL_ICON_SIZE))
                    .text_color(theme.status_error),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(spacing::XXS))
                    .child(choice.label.clone())
                    .child(
                        div()
                            .id(("model-retry", index))
                            .debug_selector(|| "model-selection-retry".to_owned())
                            .underline()
                            .child("Retry"),
                    ),
            )
            .into_any_element()
    }
}

fn retry_row_paint<T: gpui::Styled + gpui::InteractiveElement + IntoElement>(
    row: T,
    highlighted: bool,
    keyboard: bool,
    cx: &App,
) -> T {
    let hover = cx.hull_theme().hover;
    row.when(highlighted && !keyboard, |row| row.bg(hover))
        .when(highlighted && keyboard, |row| {
            crate::components::composer_menu_row_focus(row, cx)
        })
        .hover(|row| row.bg(hover))
}

fn model_choice_label(
    index: usize,
    label: String,
    tooltip: String,
    indented: bool,
) -> impl IntoElement {
    div()
        .id(("model-choice-label", index))
        .when(indented, |label| label.ml(px(MODEL_LABEL_INDENT)))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(label)
        .managed_tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

fn model_tag(tag: &ModelTag, cx: &Context<ModelMenu>) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .h(px(MODEL_TAG_HEIGHT))
        .flex_none()
        .px(px(MODEL_TAG_PADDING))
        .flex()
        .items_center()
        .when(matches!(tag, ModelTag::Pending), |badge| {
            badge.bg(theme.surface)
        })
        .when(!matches!(tag, ModelTag::Pending), |badge| {
            badge.border_1().border_color(theme.border)
        })
        .rounded(px(spacing::XXS))
        .text_size(px(LABEL_SIZE))
        .text_color(theme.text_muted)
        .child(tag.label())
}

/// The neutral empty-connection heading from the named model-menu frame.
pub(super) fn not_connected_status(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id("model-not-connected-status")
        .role(gpui::Role::Status)
        .aria_label("No provider connected")
        .h(px(MODEL_NOT_CONNECTED_HEIGHT))
        .mb(px(super::MODEL_ROW_GAP))
        .flex()
        .items_center()
        .gap(px(MODEL_TAG_PADDING))
        .pl(px(MODEL_HEADING_INSET))
        .text_size(px(MODEL_NOT_CONNECTED_LABEL_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(
            Icon::new(gpui_kit::assets::IconName::Plug)
                .size(px(super::MODEL_ICON_SIZE))
                .text_color(theme.text_faint),
        )
        .child("No provider connected")
        .test_support()
}

pub(super) fn unavailable_status(
    title: &str,
    detail: Option<&str>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let accessibility =
        detail.map_or_else(|| title.to_owned(), |detail| format!("{title}. {detail}"));
    div()
        .id("model-unavailable-status")
        .role(gpui::Role::Status)
        .aria_label(accessibility)
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_color(theme.text_muted)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(MODEL_ICON_SIZE))
                        .text_color(theme.status_waiting),
                )
                .child(div().min_w_0().child(title.to_owned())),
        )
        .when_some(detail, |row, detail| {
            row.child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(theme.text_muted)
                    .child(detail.to_owned()),
            )
        })
        .test_support()
}

pub(super) fn choice_accessible_label(
    choice: &ModelPickerChoice,
    route_suffix: Option<&str>,
) -> String {
    let mut label = if choice.selected && !enabled(choice) {
        format!("{} · Saved", choice.label)
    } else {
        choice.label.clone()
    };
    for tag in &choice.tags {
        label.push_str(", ");
        label.push_str(tag.spoken());
    }
    if let Some(route_suffix) = route_suffix {
        label.push_str(", ");
        label.push_str(route_suffix.strip_prefix(" · ").unwrap_or(route_suffix));
    }
    if let Some(reason) = &choice.disabled_reason {
        label.push_str(", ");
        label.push_str(reason);
    }
    if choice.style == ModelPickerChoiceStyle::InlineRetry {
        format!("{} Retry", choice.label)
    } else {
        label
    }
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
