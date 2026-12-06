//! The three states every list screen shows before or instead of its rows:
//! loading, empty and failed with Retry. Screens pass their own words so the
//! copy stays specific, while spacing, colour and the Retry control match.

use crate::theme::ActiveHullTheme as _;
use gpui::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Disableable, Icon, button::Button, h_flex};
use gpui_kit::TestSupportExt;

use crate::theme::{BODY_LINE_HEIGHT, BODY_SIZE, ICON_SIZE, META_SIZE, spacing};

/// A muted one-line note while the first page is on its way.
pub(crate) fn loading_state(label: &'static str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    h_flex()
        .py(px(spacing::SM))
        .gap(px(spacing::SM))
        .items_center()
        .text_color(theme.text_muted)
        .child(crate::hull_spinner::hull_spinner(
            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
            true,
            cx,
        ))
        .child(label)
}

pub(crate) fn loading_status(
    id: &'static str,
    label: &'static str,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    loading_state(label, cx)
        .id(id)
        .role(gpui::Role::Status)
        .aria_label(label)
}

/// A muted, single-line empty state inside an existing list or section.
pub(crate) fn empty_state_note(label: impl Into<gpui::SharedString>, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .py(px(spacing::SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(label.into())
}

/// An icon, a short title and one sentence on what to do next.
pub(crate) fn empty_state(
    icon: impl Into<Icon>,
    title: &'static str,
    body: &'static str,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .pt(px(spacing::XXS))
        .pb(px(spacing::XS))
        .child(
            Icon::new(icon)
                .size(px(ICON_SIZE))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .mt(px(spacing::XXS))
                .text_size(px(BODY_SIZE))
                .line_height(px(BODY_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .line_height(px(BODY_LINE_HEIGHT - 1.0))
                .text_color(theme.text_muted)
                .child(body),
        )
}

/// What failed, with a Retry button beside it. Pass `retry_disabled` while
/// the previous attempt is still in flight so it cannot be sent twice.
pub(crate) fn error_state(
    id: impl Into<ElementId>,
    message: impl Into<gpui::SharedString>,
    retry_disabled: bool,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &gpui::App,
) -> impl IntoElement {
    let retry_id = id.into();
    let retry_button = crate::components::action_button(
        retry_id.clone(),
        crate::components::ActionVariant::Default,
        crate::components::ActionSize::Small,
    )
    .label("Retry")
    .disabled(retry_disabled)
    .on_click(on_retry);
    error_state_with_button(retry_id, message, retry_button, cx)
}

pub(crate) fn error_state_with_button(
    retry_id: ElementId,
    message: impl Into<gpui::SharedString>,
    retry_button: Button,
    cx: &App,
) -> gpui::Div {
    let message_id = ElementId::NamedChild(std::sync::Arc::new(retry_id), "message".into());
    error_row(error_message(message_id, message.into(), cx), retry_button)
}

/// Enter on a focused Retry must activate it, not reach an enclosing dialog's Confirm binding.
pub(crate) fn error_row_bindings() -> [gpui::KeyBinding; 1] {
    [gpui::KeyBinding::new(
        "enter",
        gpui::NoAction,
        Some(ERROR_ROW_CONTEXT),
    )]
}

const ERROR_ROW_CONTEXT: &str = "ErrorRow";

pub(crate) fn error_row(content: impl IntoElement, retry_button: Button) -> gpui::Div {
    h_flex()
        .key_context(ERROR_ROW_CONTEXT)
        .items_center()
        .gap(px(spacing::SM))
        .child(div().min_w_0().flex_shrink(1.).child(content))
        .child(retry_button.flex_shrink_0())
}

pub(crate) fn error_message(
    id: ElementId,
    message: gpui::SharedString,
    cx: &App,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .role(gpui::Role::Label)
        .aria_label(message.clone())
        .text_color(cx.hull_theme().status_error)
        .child(message)
        .test_support()
}
