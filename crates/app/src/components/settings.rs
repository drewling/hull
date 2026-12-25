//! The one Settings layout (docs/design/screens/settings.md): page header, section, group and row.
//! No lines: headings, space and the group's soft fill separate things.

use gpui::{FontWeight, IntoElement, ParentElement as _, Styled as _, div, prelude::*, px};
use gpui_component::h_flex;

use crate::theme::{
    ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, CONTROL_RADIUS, META_SIZE,
    RELAXED_LINE_HEIGHT, SETTINGS_GROUP_RADIUS, SETTINGS_ROW_META_LINE_HEIGHT,
    SETTINGS_ROW_MIN_HEIGHT, SETTINGS_ROW_TEXT_GAP, SURFACE_RADIUS, TITLE_SIZE, spacing,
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

/// A heading, with an optional line under it, over its group of rows. Every group has one unless it
/// is the only group on the page.
pub(crate) fn settings_section(
    title: impl IntoElement,
    help: Option<&'static str>,
    group: impl IntoElement,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                // In line with the row text: the group's inset plus the row's padding.
                .px(px(spacing::XXS + spacing::XS))
                .child(
                    div()
                        .text_size(px(TITLE_SIZE))
                        .line_height(px(RELAXED_LINE_HEIGHT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title),
                )
                .children(help.map(|help| {
                    div()
                        .text_size(px(META_SIZE))
                        .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .child(help)
                })),
        )
        .child(group)
}

/// The softly filled surface rows sit on. No lines inside and no outline, except with Increase
/// contrast. Groups never nest.
pub(crate) fn settings_group(cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .p(px(spacing::XXS))
        .rounded(px(SETTINGS_GROUP_RADIUS))
        .bg(if theme.dark {
            theme.raised
        } else {
            theme.surface
        })
        .when(theme.increase_contrast, |group| {
            group.border_1().border_color(theme.border)
        })
}

/// The box of one row in a group, so a clickable row's hover follows the group's rounded shape.
pub(crate) fn settings_row_box<E: Styled>(row: E) -> E {
    row.w_full()
        .min_w_0()
        .min_h(px(SETTINGS_ROW_MIN_HEIGHT))
        .items_center()
        .gap(px(spacing::MD))
        .px(px(spacing::XS))
        .py(px(spacing::XS))
        .rounded(px(CONTROL_RADIUS))
}

/// The row every Settings list is made of. Controls follow the text; a `w_full` child is a wide
/// choice and wraps under it.
pub(crate) fn settings_row_shell() -> gpui::Div {
    settings_row_box(div().flex().flex_wrap())
}

/// The square in front of a row that leads somewhere or stands for a thing.
pub(crate) fn settings_tile(cx: &gpui::App) -> gpui::Div {
    div()
        .size(px(SETTINGS_ROW_MIN_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(SURFACE_RADIUS))
        .bg(cx.hull_theme().bg)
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
    settings_row_shell().child(settings_row_text(title, help, cx))
}
