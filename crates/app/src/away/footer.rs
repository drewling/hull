use crate::theme::ActiveHullTheme as _;
use gpui::{App, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::switch::Switch;
use gpui_component::{Disableable, Icon, Sizable};

use crate::theme::{
    BODY_SIZE, SEAT_ROW_HEIGHT, SIDEBAR_ROW_PAD_X as ROW_PAD_X, SIDEBAR_STATUS_GAP as STATUS_GAP,
    SIDEBAR_STATUS_SLOT as STATUS_SLOT,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayFooterStatus {
    Loading,
    Present,
    Away,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayBriefingState {
    Hidden,
    Available,
    Failed,
}

impl AwayFooterStatus {
    pub(crate) const fn accessible_label(self) -> &'static str {
        match self {
            Self::Away => "I'm away, on",
            Self::Present => "I'm away, off",
            Self::Loading => "I'm away, status loading",
            Self::Unavailable => "I'm away, status unavailable",
        }
    }

    pub(crate) const fn tooltip(self) -> &'static str {
        match self {
            Self::Away => {
                "Away mode is on. Hull may answer ordinary blocked decisions. Turn off when you return."
            }
            Self::Present => "Turn on Away mode to let Hull answer ordinary blocked decisions.",
            Self::Loading => "Loading Away status",
            Self::Unavailable => "Away status is unavailable",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AwayFooterState {
    pub(crate) status: AwayFooterStatus,
    pub(crate) busy: bool,
    pub(crate) briefing: AwayBriefingState,
}

pub(crate) fn render(
    state: AwayFooterState,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &gpui::App,
) -> impl IntoElement {
    let (status, briefing) = (state.status, state.briefing);
    let theme = cx.hull_theme();
    let checked = matches!(status, AwayFooterStatus::Away);
    let disabled =
        state.busy || !matches!(status, AwayFooterStatus::Present | AwayFooterStatus::Away);
    let label = status.accessible_label();
    let tooltip = status.tooltip();
    let (briefing_label, briefing_accessibility_label, briefing_tooltip) =
        briefing_copy(briefing == AwayBriefingState::Failed);
    let (on_change, on_open) = (std::rc::Rc::new(on_change), std::rc::Rc::new(on_open));
    let icon = away_icon();
    let switch_on_change = on_change.clone();
    let switch = Switch::new("away-mode")
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .tooltip(tooltip)
        .on_change(move |checked, window, cx| switch_on_change(checked, window, cx));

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
        .child(away_label(checked, cx))
        .when(briefing != AwayBriefingState::Hidden, |row| {
            let on_open = on_open.clone();
            row.child(
                Button::new("away-briefing-reopen")
                    .label(briefing_label)
                    .small()
                    .ghost()
                    .accessibility_label(briefing_accessibility_label)
                    .tooltip(briefing_tooltip)
                    .on_click(move |_, window, cx| on_open(window, cx)),
            )
        })
        .child(switch)
        .into_any_element()
}

fn away_icon() -> Icon {
    Icon::default()
        .path("icons/moon.svg")
        .size(px(crate::theme::SIDEBAR_NAV_ICON_SIZE))
}

fn away_label(checked: bool, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .flex_1()
        .when(checked, |label| label.text_color(theme.accent))
        .child("I'm away")
}

pub(crate) fn briefing_copy(failed: bool) -> (&'static str, &'static str, &'static str) {
    if failed {
        (
            "Retry",
            "Retry latest Away briefing",
            "The Away briefing could not load. Click to retry.",
        )
    } else {
        (
            "Briefing",
            "Open latest Away briefing",
            "While you were away",
        )
    }
}
