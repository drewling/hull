//! The three states every list screen shows before or instead of its rows:
//! loading, empty and failed with Retry. Screens pass their own words so the
//! copy stays specific, while spacing, colour and the Retry control match.

use gpui::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::spinner::Spinner;
use gpui_component::{Disableable, Icon, IconName, Sizable, button::Button, h_flex};
use gpui_kit::TestSupportExt;

use crate::theme::{ICON_SIZE, META_SIZE, Theme, spacing};

/// A muted one-line note while the first page is on its way.
pub(crate) fn loading_state(label: &'static str, theme: &Theme) -> impl IntoElement {
    h_flex()
        .py(px(spacing::SM))
        .gap(px(spacing::SM))
        .items_center()
        .text_color(theme.text_muted)
        .child(
            Spinner::new()
                .with_size(gpui::px(crate::theme::HULL_SPINNER_INLINE_SIZE))
                .color(
                    (if theme.increase_contrast {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .into(),
                ),
        )
        .child(label)
}

/// A muted, single-line empty state inside an existing list or section.
pub(crate) fn empty_state_note(label: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .py(px(spacing::SM))
        .text_size(px(META_SIZE))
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
    empty_state_inner(Some(icon), title, body, theme)
}

/// A short title and one sentence for empty states that should not use an icon.
pub(crate) fn empty_state_without_icon(
    title: &'static str,
    body: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    empty_state_inner(None, title, body, theme)
}

fn empty_state_inner(
    icon: Option<IconName>,
    title: &'static str,
    body: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    let title_element = div().font_weight(gpui::FontWeight::MEDIUM).child(title);
    let title_element = if icon.is_some() {
        title_element.mt(px(spacing::SM))
    } else {
        title_element
    };

    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .py(px(spacing::XS))
        .children(icon.map(|icon| {
            Icon::new(icon)
                .size(px(ICON_SIZE))
                .text_color(theme.text_faint)
        }))
        .child(title_element)
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        )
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
    error_state_inner(id, message, retry_disabled, on_retry, theme, None)
}

pub(crate) fn error_state_with_debug_selector(
    id: impl Into<ElementId>,
    message: &'static str,
    retry_disabled: bool,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
    debug_selector: &'static str,
) -> impl IntoElement {
    error_state_inner(
        id,
        message,
        retry_disabled,
        on_retry,
        theme,
        Some(debug_selector),
    )
}

fn error_state_inner(
    id: impl Into<ElementId>,
    message: &'static str,
    retry_disabled: bool,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: &Theme,
    debug_selector: Option<&'static str>,
) -> impl IntoElement {
    let retry_id = id.into();
    let message_id = ElementId::NamedChild(std::sync::Arc::new(retry_id.clone()), "message".into());
    let retry_button = Button::new(retry_id)
        .label("Retry")
        .small()
        .outline()
        .disabled(retry_disabled);
    let retry_button = if let Some(debug_selector) = debug_selector {
        retry_button
            .debug_selector(move || debug_selector.into())
            .on_click(on_retry)
            .into_any_element()
    } else {
        retry_button.on_click(on_retry).into_any_element()
    };

    h_flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(
            div()
                .id(message_id)
                .role(gpui::Role::Label)
                .aria_label(message)
                .text_color(theme.status_error)
                .child(message)
                .test_support(),
        )
        .child(retry_button)
}
