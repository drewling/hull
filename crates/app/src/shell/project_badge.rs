use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};

use crate::theme::{
    PROJECT_COUNT_BADGE_DOT_SIZE, PROJECT_COUNT_BADGE_HEIGHT, PROJECT_COUNT_BADGE_MIN_WIDTH,
    PROJECT_COUNT_BADGE_PAD_X, PROJECT_COUNT_BADGE_RAIL_OFFSET, PROJECT_COUNT_BADGE_RING_WIDTH,
    PROJECT_COUNT_BADGE_TEXT_SIZE, Theme,
};

#[derive(Clone, Copy)]
pub(super) enum ProjectBadge {
    Count(usize),
    Dot,
}

pub(super) fn project_count_badge(badge: ProjectBadge, theme: &Theme) -> AnyElement {
    let base = div()
        .absolute()
        .top(px(-PROJECT_COUNT_BADGE_RAIL_OFFSET))
        .right(px(-PROJECT_COUNT_BADGE_RAIL_OFFSET))
        .rounded_full()
        .border(px(PROJECT_COUNT_BADGE_RING_WIDTH))
        .border_color(theme.surface)
        .bg(theme.accent);
    match badge {
        ProjectBadge::Count(count) => base
            .min_w(px(
                PROJECT_COUNT_BADGE_MIN_WIDTH + 2.0 * PROJECT_COUNT_BADGE_RING_WIDTH
            ))
            .h(px(
                PROJECT_COUNT_BADGE_HEIGHT + 2.0 * PROJECT_COUNT_BADGE_RING_WIDTH
            ))
            .px(px(PROJECT_COUNT_BADGE_PAD_X))
            .text_color(theme.bg)
            .text_size(px(PROJECT_COUNT_BADGE_TEXT_SIZE))
            .line_height(px(PROJECT_COUNT_BADGE_HEIGHT))
            .text_center()
            .child(if count > 9 {
                "9+".to_owned()
            } else {
                count.to_string()
            })
            .into_any_element(),
        ProjectBadge::Dot => base
            .size(px(
                PROJECT_COUNT_BADGE_DOT_SIZE + 2.0 * PROJECT_COUNT_BADGE_RING_WIDTH
            ))
            .into_any_element(),
    }
}
