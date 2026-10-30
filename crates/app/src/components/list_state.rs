//! The three states every list screen shows before or instead of its rows:
//! loading, empty and failed with Retry. Screens pass their own words so the
//! copy stays specific, while spacing, colour and the Retry control match.

use gpui::{
    App, ClickEvent, ElementId, IntoElement, ParentElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
};

use crate::theme::{ICON_SIZE, META_SIZE, Theme, spacing};

/// A muted one-line note while the first page is on its way.
pub(crate) fn loading_state(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .py(px(spacing::SM))
        .text_color(theme.text_muted)
        .child(label)
}

/// An icon, a short title and one sentence on what to do next.
pub(crate) fn empty_state(
    icon: IconName,
    title: &'static str,
    body: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    empty_state_inner(icon, title, Some(body), theme)
}

/// An icon and one short message when the screen has no additional guidance to show.
pub(crate) fn empty_state_title_only(
    icon: IconName,
    title: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    empty_state_inner(icon, title, None, theme)
}

fn empty_state_inner(
    icon: IconName,
    title: &'static str,
    body: Option<&'static str>,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .py(px(spacing::XS))
        .child(
            Icon::new(icon)
                .size(px(ICON_SIZE))
                .text_color(theme.text_faint),
        )
        .child(div().font_weight(gpui::FontWeight::MEDIUM).child(title))
        .when_some(body, |state, body| {
            state.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(body),
            )
        })
}

/// What failed, with a Retry button beside it. Pass `retry_disabled` while
/// the previous attempt is still in flight so it cannot be sent twice.
pub(crate) fn error_state(
    id: impl Into<ElementId>,
    message: &'static str,
    retry_disabled: bool,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(div().text_color(theme.status_error).child(message))
        .child(
            Button::new(id)
                .label("Retry")
                .small()
                .ghost()
                .disabled(retry_disabled)
                .on_click(on_retry),
        )
}
