use super::{ToolResult, div, px, tool_call_status};
use crate::hull_spinner::{FRAME_INTERVAL, LoaderMode};
use crate::interaction_motion::LABEL_SWEEP;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use std::time::Duration;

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
        let label = gpui::StyledText::new(self.label)
            .with_highlights((self.problem > 0).then_some((0..self.problem, problem)));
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
                    .child(
                        div()
                            .relative()
                            .min_w_0()
                            .text_ellipsis()
                            .child(label)
                            .children(self.running.then(label_shimmer)),
                    )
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

/// How wide the soft band that crosses a running label is.
const SHIMMER_WIDTH: f32 = 48.0;
/// The share of the background mixed over the letters in the middle of the band.
const SHIMMER_STRENGTH: f32 = 0.6;

/// A soft band of the chat's background that crosses a running label: it dims the letters it
/// passes and cannot be seen between them. The window moves it as it does the loader, so no view
/// renders again; `ShimmerText` would render the whole chat on every display refresh.
fn label_shimmer() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |bounds, (), window, cx| {
            let theme = cx.hull_theme();
            if theme.increase_contrast || cx.reduce_motion() {
                return;
            }
            let ground = gpui::Hsla::from(theme.bg);
            let height = f32::from(bounds.size.height);
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{SHIMMER_WIDTH}\" height=\"{height}\">\
                 <linearGradient id=\"band\"><stop offset=\"0\" stop-opacity=\"0\"/>\
                 <stop offset=\"0.5\"/><stop offset=\"1\" stop-opacity=\"0\"/></linearGradient>\
                 <rect width=\"{SHIMMER_WIDTH}\" height=\"{height}\" fill=\"url(#band)\"/></svg>"
            );
            let scale = window.scale_factor();
            let travel = f32::from(bounds.size.width) + SHIMMER_WIDTH;
            // The window's shared clock sets the place, so a changing label never restarts it.
            let motion = move |elapsed: Duration| {
                let into = (elapsed.as_nanos() % LABEL_SWEEP.as_nanos()) as u64;
                let across = Duration::from_nanos(into).div_duration_f32(LABEL_SWEEP);
                gpui::TransformationMatrix {
                    translation: [(travel * across - SHIMMER_WIDTH) * scale, 0.0],
                    ..gpui::TransformationMatrix::unit()
                }
            };
            let band =
                gpui::Bounds::new(bounds.origin, gpui::size(px(SHIMMER_WIDTH), bounds.size.height));
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                window.paint_layer(|window| {
                    // Unseen on its own colour. It gives the layer the whole label's bounds, so a
                    // tooltip or menu over any of the label draws above the band.
                    window.paint_quad(gpui::fill(bounds, ground.opacity(1.0 / 255.0)));
                    if let Err(error) = window.paint_sampled_svg(
                        band,
                        "hull-label-shimmer".into(),
                        svg.as_bytes(),
                        ground.opacity(SHIMMER_STRENGTH),
                        FRAME_INTERVAL,
                        motion,
                        cx,
                    ) {
                        tracing::warn!(%error, "could not paint the label shimmer");
                    }
                });
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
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
        hull_core::ToolOutcome::Error { code, .. }
            if code == hull_core::ToolOutcome::AWAITING_USER =>
        {
            gpui_kit::assets::IconName::CircleMinus
        }
        hull_core::ToolOutcome::Error { code, .. } if code != "tool_unavailable" => {
            gpui_kit::assets::IconName::X
        }
        hull_core::ToolOutcome::Error { .. } => gpui_kit::assets::IconName::TriangleAlert,
    }
}
