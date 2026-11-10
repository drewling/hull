use crate::theme::ActiveHullTheme as _;
use gpui::{App, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::switch::Switch;
use gpui_component::{Disableable, Icon, Sizable};

use crate::theme::{
    BODY_SIZE, ICON_SIZE, SEAT_ROW_HEIGHT, SIDEBAR_ROW_PAD_X as ROW_PAD_X,
    SIDEBAR_STATUS_GAP as STATUS_GAP, SIDEBAR_STATUS_SLOT as STATUS_SLOT,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayFooterStatus {
    Loading,
    Present,
    Away,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayFooterLayout {
    Full,
    Compact,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayBriefingState {
    Hidden,
    Available,
    Failed,
}

impl AwayFooterStatus {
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
            Self::Away => {
                "Away mode is on. Hull may answer ordinary blocked decisions. Turn off when you return."
            }
            Self::Present => "Turn on Away mode to let Hull answer ordinary blocked decisions.",
            Self::Loading => "Loading Away status",
            Self::Unavailable => "Away status is unavailable",
        }
    }
}

pub(crate) fn render(
    status: AwayFooterStatus,
    layout: AwayFooterLayout,
    busy: bool,
    briefing: AwayBriefingState,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let checked = matches!(status, AwayFooterStatus::Away);
    let disabled = busy || !matches!(status, AwayFooterStatus::Present | AwayFooterStatus::Away);
    let label = status.accessible_label();
    let tooltip = status.tooltip();
    let briefing_error = briefing == AwayBriefingState::Failed;
    let briefing_label = if briefing_error { "Retry" } else { "Briefing" };
    let briefing_accessibility_label = if briefing_error {
        "Retry latest Away briefing"
    } else {
        "Open latest Away briefing"
    };
    let briefing_tooltip = if briefing_error {
        "The Away briefing could not load. Click to retry."
    } else {
        "While you were away"
    };
    let on_change = std::rc::Rc::new(on_change);
    let on_open = std::rc::Rc::new(on_open);
    let icon = away_icon(layout);
    let switch_on_change = on_change.clone();
    let switch = Switch::new("away-mode")
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .tooltip(tooltip)
        .on_change(move |checked, window, cx| switch_on_change(checked, window, cx));

    if layout == AwayFooterLayout::Compact {
        let next_checked = !checked;
        let compact_on_change = on_change.clone();
        let compact_button = Button::new("away-mode-compact")
            .ghost()
            .w(px(crate::theme::SIDEBAR_RAIL_BUTTON))
            .h(px(crate::theme::SIDEBAR_RAIL_BUTTON))
            .justify_center()
            .disabled(disabled)
            .accessibility_label(label)
            .tooltip(tooltip)
            .child(div().relative().child(icon).when(checked, |icon| {
                icon.child(
                    div()
                        .absolute()
                        .right(px(-3.))
                        .bottom(px(-3.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(theme.accent),
                )
            }))
            .on_click(move |_, window, cx| compact_on_change(&next_checked, window, cx));
        let mut compact_row = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .child(compact_button);
        if briefing != AwayBriefingState::Hidden {
            compact_row = compact_row.child(
                Button::new("away-briefing-reopen-compact")
                    .icon(gpui_component::IconName::FileText)
                    .ghost()
                    .w(px(crate::theme::SIDEBAR_RAIL_BUTTON))
                    .h(px(crate::theme::SIDEBAR_RAIL_BUTTON))
                    .accessibility_label(briefing_accessibility_label)
                    .tooltip(briefing_tooltip)
                    .on_click(move |_, window, cx| on_open(window, cx)),
            );
        }
        return compact_row.into_any_element();
    }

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

fn away_icon(layout: AwayFooterLayout) -> Icon {
    Icon::default()
        .path("icons/moon.svg")
        .size(px(match layout {
            AwayFooterLayout::Full => crate::theme::SIDEBAR_NAV_ICON_SIZE,
            AwayFooterLayout::Compact => ICON_SIZE,
        }))
}

fn away_label(checked: bool, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .flex_1()
        .when(checked, |label| label.text_color(theme.accent))
        .child("I'm away")
}
