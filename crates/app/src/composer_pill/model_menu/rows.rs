//! Model rows of the picker: the row and its tags, the removed or retry rows, and the labels they expose.

use crate::theme::ActiveHullTheme as _;
use gpui::{App, Context, IntoElement, div, prelude::*, px};
use gpui_component::{Selectable, list::ListItem, tooltip::Tooltip};
use gpui_kit::TestSupportExt;

use super::{
    MODEL_ICON_SIZE, MODEL_ROW_HEIGHT, MODEL_ROW_INSET_LEFT, MODEL_ROW_INSET_RIGHT,
    MODEL_SKELETON_HEIGHT, MODEL_SKELETON_WIDTHS, MODEL_TAG_HEIGHT, MODEL_TAG_PADDING, ModelMenu,
    enabled, is_model,
};
use crate::composer_pill::{ModelChoiceTarget, ModelPickerChoice};
use crate::theme::{LABEL_SIZE, META_SIZE, spacing};

impl ModelMenu {
    pub(super) fn item(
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

    pub(super) fn row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        keyboard: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if matches!(choice.target, Some(ModelChoiceTarget::Retry)) {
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

    pub(super) fn retry_row(
        &self,
        index: usize,
        choice: &ModelPickerChoice,
        cx: &Context<Self>,
    ) -> ListItem {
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
pub(super) fn loading_status(cx: &App) -> impl IntoElement + use<> {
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
        Some(ModelChoiceTarget::Configured(hull_core::SeatModelTarget::Explicit(route))) => {
            Some(route.route_id.as_str())
        }
        Some(ModelChoiceTarget::Catalog { source_route, .. }) => Some(source_route.as_str()),
        _ => None,
    }
}

pub(super) fn choice_accessible_label(choice: &ModelPickerChoice) -> String {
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
    if matches!(choice.target, Some(ModelChoiceTarget::Retry)) {
        "Couldn't load saved selection. Retry".to_owned()
    } else if let Some(reason) = &choice.disabled_reason {
        format!("{label}, {detail}, unavailable: {reason}")
    } else {
        format!("{label}, {detail}")
    }
}

/// Approved FigCraft provider marks, shipped unmodified. Each mark is drawn in its exported fill colour.
pub(super) fn provider_mark(provider: &str, dark: bool) -> Option<(&'static str, u32)> {
    match provider {
        "OpenAI" if dark => Some(("provider/openai-dark.svg", 0xECECEF)),
        "OpenAI" => Some(("provider/openai-light.svg", 0x18181B)),
        "Anthropic" => Some(("provider/anthropic.svg", 0xD97757)),
        _ => None,
    }
}
