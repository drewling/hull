//! The one Settings layout (docs/design/screens/settings.md): page header, section and divider row.

use gpui::{FontWeight, IntoElement, ParentElement as _, Styled as _, div, prelude::*, px};
use gpui_component::h_flex;

use crate::theme::{
    ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, RELAXED_LINE_HEIGHT,
    SETTINGS_ROW_META_LINE_HEIGHT, SETTINGS_ROW_TEXT_GAP, TITLE_SIZE, spacing,
};

/// A page: its title with the page actions on the title line, one line of subtitle, then whatever
/// sections and row lists the caller appends.
pub(crate) fn settings_page(
    title: impl IntoElement,
    subtitle: impl IntoElement,
    actions: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div().w_full().flex().flex_col().gap(px(spacing::LG)).child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        super::page_title(title)
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text),
                    )
                    .children(actions),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .line_height(px(BODY_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(subtitle),
            ),
    )
}

/// A heading, with an optional mark at its right and line under it, over the appended rows.
pub(crate) fn settings_section(
    title: impl IntoElement,
    help: Option<&'static str>,
    trailing: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div().w_full().flex().flex_col().child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .pb(px(spacing::XXS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TITLE_SIZE))
                            .line_height(px(RELAXED_LINE_HEIGHT))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(title),
                    )
                    .children(trailing),
            )
            .children(help.map(|help| {
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(help)
            })),
    )
}

/// The divider row every Settings list is made of. Controls follow the text; a `w_full` child is a
/// wide choice and wraps under it.
pub(crate) fn settings_row_shell(cx: &gpui::App) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(spacing::MD))
        .py(px(spacing::XS))
        .border_b_1()
        .border_color(cx.hull_theme().border)
}

/// A row's title over its muted help lines, for rows that lead with something else.
pub(crate) fn settings_row_text(
    title: impl IntoElement,
    help: impl IntoIterator<Item = impl IntoElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let help = help
        .into_iter()
        .map(IntoElement::into_any_element)
        .collect::<Vec<_>>();
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(SETTINGS_ROW_TEXT_GAP))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .line_height(px(BODY_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .when(!help.is_empty(), |column| {
            column.child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .children(help),
            )
        })
}

pub(crate) fn settings_row(
    title: impl IntoElement,
    help: impl IntoIterator<Item = impl IntoElement>,
    cx: &gpui::App,
) -> gpui::Div {
    settings_row_shell(cx).child(settings_row_text(title, help, cx))
}
