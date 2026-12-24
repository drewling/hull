use super::{ToolResult, div, px, tool_call_status};
use crate::hull_spinner::LoaderMode;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::shimmer::ShimmerText;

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

/// The one activity row in chat: icon, label, optional trailing content and a chevron. It has no
/// box, so its icon and chevron sit on the edges of the message text.
pub(in crate::transcript) struct ActivityRow {
    pub id: String,
    pub icon: gpui::AnyElement,
    pub label: String,
    /// How much of the label, from its start, names what went wrong; it stays red in every state.
    pub problem: usize,
    /// A second, smaller text beside the label.
    pub preview: Option<String>,
    pub trailing: Option<gpui::AnyElement>,
    pub open: bool,
    /// What it names is running now, so its label shimmers.
    pub running: bool,
    pub accessibility_label: String,
    pub tooltip: &'static str,
}

impl ActivityRow {
    /// The row, inset like message text. A click or Return on it calls `on_click`.
    pub(in crate::transcript) fn render(
        self,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        cx: &gpui::App,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let strong = theme.text;
        let rest = if self.open { strong } else { theme.text_muted };
        let problem = gpui::HighlightStyle {
            color: Some(theme.status_error.into()),
            font_weight: Some(gpui::FontWeight::MEDIUM),
            ..Default::default()
        };
        // The shimmer asks for a frame on every refresh, so only a running row may have one.
        let label = if self.running && !theme.increase_contrast {
            // A fixed id: the default is the text, and a new count would restart the sweep.
            ShimmerText::new(self.label)
                .id(gpui::ElementId::Name(format!("{}-shimmer", self.id).into()))
                .into_any_element()
        } else {
            gpui::StyledText::new(self.label)
                .with_highlights((self.problem > 0).then_some((0..self.problem, problem)))
                .into_any_element()
        };
        let content = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::spacing::ICON_GAP))
            .text_left()
            .text_size(px(crate::theme::BODY_SIZE))
            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
            .font_weight(gpui::FontWeight::NORMAL)
            // One slot for every icon and the loader, so a label never shifts when a call ends.
            .child(
                div()
                    .flex_none()
                    .size(px(crate::theme::ICON_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.icon),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::spacing::XXS))
                    .child(div().min_w_0().text_ellipsis().child(label))
                    .children(self.preview.map(|preview| {
                        div()
                            .min_w_0()
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(theme.text_muted)
                            .text_ellipsis()
                            .child(preview)
                    })),
            )
            .children(self.trailing)
            .child(
                div()
                    .flex_none()
                    .child(crate::components::DisclosureChevron::new(
                        gpui::ElementId::Name(format!("{}-chevron", self.id).into()),
                        self.open,
                        crate::theme::ICON_SIZE,
                    )),
            );
        let id = self.id;
        let button = Button::new(id.clone())
            // Text colour is the whole hover, pressed and open state: there is no fill.
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(rest.into())
                    .hover_foreground(strong.into()),
            )
            .active(move |style| style.text_color(strong.opacity(0.7)))
            .debug_selector(move || id.clone())
            .accessibility_label(self.accessibility_label)
            .tooltip(self.tooltip)
            .child(content)
            .on_click(on_click)
            .w_full()
            .min_w_0()
            .h(px(crate::theme::LIST_ROW_HEIGHT))
            .px_0();
        div()
            .w_full()
            .min_w_0()
            .px(px(crate::theme::spacing::MD))
            .child(button)
    }
}

/// The icon leading a call's row. `pending` is how the loader moves while there is no result;
/// `None` means the result is on a page not loaded yet.
pub(super) fn status_icon(
    result: Option<&ToolResult>,
    pending: Option<LoaderMode>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let muted = cx.hull_theme().text_muted;
    match (result, pending) {
        (Some(result), _) => gpui_component::Icon::new(tool_call_status_icon(result))
            .text_color(tool_call_status(Some(result), cx).1)
            .into_any_element(),
        (None, None) => gpui_component::Icon::new(gpui_kit::assets::IconName::Ellipsis)
            .text_color(muted)
            .into_any_element(),
        (None, Some(mode)) => {
            crate::hull_spinner::hull_spinner_for(mode, crate::theme::ICON_SIZE, true, cx)
        }
    }
}

fn tool_call_status_icon(result: &ToolResult) -> gpui_kit::assets::IconName {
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
