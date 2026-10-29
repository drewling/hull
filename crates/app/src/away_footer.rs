use gpui::{App, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use gpui_component::{Disableable, Icon, Sizable, tooltip::Tooltip};
use gpui_component::switch::Switch;

use crate::{
    sidebar::{ROW_PAD_X, STATUS_GAP, STATUS_SLOT},
    theme::{BODY_SIZE, SEAT_ROW_HEIGHT, Theme},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayFooterStatus {
    Loading,
    Present,
    Away,
    Unavailable,
}

impl AwayFooterStatus {
    const fn checked(self) -> bool {
        matches!(self, Self::Away)
    }

    const fn interactive(self) -> bool {
        matches!(self, Self::Present | Self::Away)
    }

    const fn accessible_label(self) -> &'static str {
        match self {
            Self::Away => "I'm away, on",
            Self::Present => "I'm away, off",
            Self::Loading => "I'm away, status loading",
            Self::Unavailable => "I'm away, status unavailable",
        }
    }

    const fn tooltip(self) -> &'static str {
        match self {
            Self::Away => "Away mode is on. Hull may answer ordinary blocked decisions. Turn off when you return.",
            Self::Present => "Turn on Away mode to let Hull answer ordinary blocked decisions.",
            Self::Loading => "Loading Away status",
            Self::Unavailable => "Away status is unavailable",
        }
    }
}

pub(crate) fn render(
    theme: &Theme,
    status: AwayFooterStatus,
    compact: bool,
    busy: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let checked = status.checked();
    let disabled = busy || !status.interactive();
    let label = status.accessible_label();
    let tooltip = status.tooltip();
    let icon = Icon::default()
        .path("icons/moon.svg")
        .size(px(16.));
    let switch = Switch::new("away-mode")
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .tooltip(tooltip)
        .on_change(on_change);

    theme
        .list_row(div().id("away-mode-row").flex().items_center(), checked)
        .h(px(SEAT_ROW_HEIGHT))
        .w_full()
        .px(px(ROW_PAD_X))
        .gap_x(px(STATUS_GAP))
        .text_size(px(BODY_SIZE))
        .child(
            div()
                .w(px(STATUS_SLOT))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(icon),
        )
        .when(!compact, |row| row.child(div().flex_1().child("I'm away")))
        .when(compact, |row| row.flex_1().justify_center())
        .child(switch)
}
