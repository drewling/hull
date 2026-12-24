use gpui::{Context, div, prelude::*, px};
use gpui_component::Icon;

use super::super::UserModelView;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, TITLE_SIZE, spacing};

const EMPTY_ICON_TOP_INSET: f32 = 70.0;
const EMPTY_ICON_TITLE_GAP: f32 = 20.0;
const EMPTY_TITLE_LEFT_SHIFT: f32 = 1.0;
const EMPTY_COPY_TEXT_TOP_SHIFT: f32 = 1.0;
const EMPTY_COPY_LINE_HEIGHT: f32 = 21.0;

/// The empty-state explanation wraps to centred lines of about this width.
const EMPTY_TEXT_MAX_WIDTH: f32 = 300.0;
/// The empty state's icon disc, from the frame (44px with a 14px glyph).
const EMPTY_ICON_DISC: f32 = 44.0;
/// The Learned empty icon uses the rose seat tone (FigCraft color/seat-symbol-rose), as drawn.
const EMPTY_ICON_TONE: usize = 4;

pub(super) fn render_empty_state_body(cx: &mut Context<UserModelView>) -> gpui::Div {
    let theme = cx.hull_theme();
    let copy = div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .child(
            div()
                .text_size(px(TITLE_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Nothing learned yet")
                .relative()
                .left(px(EMPTY_TITLE_LEFT_SHIFT)),
        )
        .child(
            div()
                .relative()
                .top(px(-EMPTY_COPY_TEXT_TOP_SHIFT))
                .line_height(px(EMPTY_COPY_LINE_HEIGHT))
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .text_center()
                .max_w(px(EMPTY_TEXT_MAX_WIDTH))
                .child("As you answer questions and override choices, Hull will start to build a profile here."),
        );
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(EMPTY_ICON_TITLE_GAP))
        .pt(px(EMPTY_ICON_TOP_INSET))
        .pb(px(spacing::XXXL))
        .child(
            div()
                .size(px(EMPTY_ICON_DISC))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.surface)
                .child(
                    Icon::new(gpui_kit::assets::IconName::Sparkles)
                        .text_color(theme.seat_tones[EMPTY_ICON_TONE]),
                ),
        )
        .child(copy)
}
