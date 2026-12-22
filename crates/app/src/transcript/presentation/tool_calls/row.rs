use super::{ToolFileCardDetails, ToolResult, div, is_failure_or_denied, px, tool_call_status};
use crate::hull_spinner::LoaderMode;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

pub(super) fn skill_call_title(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<String> {
    if call.name() != "skill" {
        return None;
    }
    let outcome = result?.outcome();
    let succeeded = matches!(outcome, hull_core::ToolOutcome::Success { .. });
    match call.arguments().get("name") {
        None if succeeded => Some("Listed skills".to_owned()),
        Some(name) => {
            let name = name.as_str().filter(|name| {
                !name.is_empty()
                    && name.len() <= 64
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })?;
            let action = match outcome {
                hull_core::ToolOutcome::Success { .. } => "Loaded skill",
                hull_core::ToolOutcome::Error { .. } => "Load skill",
                _ => return None,
            };
            Some(format!("{action} · {}", super::clean_tool_output(name)))
        }
        _ => None,
    }
}

pub(super) fn render_collapsed_success_tool_row(
    id: &str,
    name: &str,
    count: Option<&str>,
    expanded: bool,
    trailing: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let title = count.map_or_else(|| name.to_owned(), |count| format!("{name} · {count}"));
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::ICON_GAP))
        .child(
            div().flex_none().child(
                gpui_component::Icon::new(gpui_component::IconName::Check)
                    .size(px(crate::theme::ICON_SIZE))
                    .text_color(theme.text_muted),
            ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_left()
                .text_size(px(crate::theme::BODY_SIZE))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(title),
        )
        .children(trailing)
        .child(
            div().flex_none().child(
                crate::components::DisclosureChevron::new(
                    gpui::ElementId::Name(format!("tool-chevron-{id}").into()),
                    expanded,
                    crate::theme::ICON_SIZE,
                )
                .color(theme.text_muted),
            ),
        )
}

fn render_tool_card_title(
    name: &str,
    quiet_from: Option<usize>,
    preview: Option<&str>,
    title_color: gpui::Rgba,
    failed_or_denied: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut title = div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::XXS))
        .text_left()
        .text_size(px(crate::theme::BODY_SIZE))
        .font_weight(if failed_or_denied {
            gpui::FontWeight::MEDIUM
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(title_color)
        .child(
            div()
                .min_w_0()
                .when(!failed_or_denied, |title| {
                    title.line_height(px(crate::theme::BODY_LINE_HEIGHT))
                })
                .text_ellipsis()
                .child(
                    gpui::StyledText::new(name.to_owned()).with_highlights(quiet_from.map(
                        |from| {
                            let quiet = gpui::HighlightStyle {
                                color: Some(theme.text_muted.into()),
                                font_weight: Some(gpui::FontWeight::NORMAL),
                                ..Default::default()
                            };
                            (from..name.len(), quiet)
                        },
                    )),
                ),
        );

    if let Some(preview) = preview {
        title = title.child(
            div()
                .min_w_0()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(preview.to_owned()),
        );
    }
    title
}

/// `pending` is how the loader moves while there is no result; `None` means the result is on a
/// page not loaded yet. `quiet_from` is where a name that leads with a problem returns to the usual text colour.
#[expect(clippy::too_many_arguments, reason = "one row for calls and stretches")]
pub(super) fn render_tool_call_row(
    id: &str,
    name: &str,
    quiet_from: Option<usize>,
    file_details: Option<&ToolFileCardDetails>,
    result: Option<&ToolResult>,
    pending: Option<LoaderMode>,
    expanded: bool,
    cx: &gpui::App,
) -> gpui::Div {
    let (_, status_color) = tool_call_status(result, cx);
    let failed_or_denied = is_failure_or_denied(result);
    let status_icon_size = if failed_or_denied {
        crate::theme::ICON_SIZE_SM
    } else {
        crate::theme::ICON_SIZE
    };
    let title_color = if failed_or_denied {
        status_color
    } else {
        cx.hull_theme().text_muted
    };
    let status_icon = match (result, pending) {
        (Some(result), _) => gpui_component::Icon::new(tool_call_status_icon(result))
            .size(px(status_icon_size))
            .text_color(status_color)
            .into_any_element(),
        (None, None) => gpui_component::Icon::new(gpui_kit::assets::IconName::Ellipsis)
            .size(px(crate::theme::ICON_SIZE))
            .text_color(cx.hull_theme().text_muted)
            .into_any_element(),
        (None, Some(mode)) => {
            crate::hull_spinner::hull_spinner_for(mode, crate::theme::ICON_SIZE, true, cx)
        }
    };
    let disclosure_icon = crate::components::DisclosureChevron::new(
        gpui::ElementId::Name(format!("tool-chevron-{id}").into()),
        expanded,
        crate::theme::ICON_SIZE,
    )
    .color(cx.hull_theme().text_muted);
    div()
        .w_full()
        .flex()
        .items_center()
        // Same gap and icon slot as a finished row, so the title never shifts when a call ends.
        .gap(px(crate::theme::spacing::ICON_GAP))
        .child(
            div()
                .flex_none()
                .size(px(crate::theme::ICON_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .child(status_icon),
        )
        .child(render_tool_card_title(
            name,
            quiet_from,
            file_details.and_then(|details| details.preview.as_deref()),
            title_color,
            failed_or_denied,
            cx,
        ))
        .child(div().flex_none().child(disclosure_icon))
}

pub(super) fn tool_call_status_icon(result: &ToolResult) -> gpui_kit::assets::IconName {
    match result.outcome() {
        hull_core::ToolOutcome::Success { content }
            if super::research_result_from_content(content)
                .is_some_and(|research| research.summary.ends_with("unavailable")) =>
        {
            gpui_kit::assets::IconName::TriangleAlert
        }
        hull_core::ToolOutcome::Success { .. } => gpui_kit::assets::IconName::Check,
        hull_core::ToolOutcome::Denied { .. } => gpui_kit::assets::IconName::X,
        hull_core::ToolOutcome::Cancelled => gpui_kit::assets::IconName::CircleX,
        hull_core::ToolOutcome::Error { code, .. } if code != "tool_unavailable" => {
            gpui_kit::assets::IconName::X
        }
        hull_core::ToolOutcome::Error { .. } => gpui_kit::assets::IconName::TriangleAlert,
    }
}
