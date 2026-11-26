use crate::theme::ActiveHullTheme as _;

#[cfg(test)]
mod tests;
use gpui::{App, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::switch::Switch;
use gpui_component::{Disableable, Icon, IconName, Sizable};

use crate::sidebar::{
    SEAT_ROW_HEIGHT, SIDEBAR_ROW_PAD_X as ROW_PAD_X, SIDEBAR_STATUS_GAP as STATUS_GAP,
    SIDEBAR_STATUS_SLOT as STATUS_SLOT,
};
use crate::theme::BODY_SIZE;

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
    let icon = away_icon();
    let on_open = std::rc::Rc::new(on_open);
    let switch = Switch::new("away-mode")
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label)
        .tooltip(tooltip)
        .on_change(on_change);

    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            theme
                .list_row(div().id("away-mode-row").flex().items_center(), checked)
                .h(px(SEAT_ROW_HEIGHT))
                .w_full()
                .pl(px(ROW_PAD_X - crate::theme::spacing::XXXS))
                .pr(px(ROW_PAD_X))
                .rounded(px(crate::theme::CONTROL_RADIUS))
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
                .child(switch),
        )
        .when(briefing != AwayBriefingState::Hidden, |footer| {
            let keyboard_open = on_open.clone();
            footer.child(
                Button::new("away-briefing-reopen")
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(SEAT_ROW_HEIGHT))
                    .px(px(ROW_PAD_X))
                    .rounded(px(crate::theme::CONTROL_RADIUS))
                    .accessibility_label(briefing_accessibility_label)
                    .tooltip(briefing_tooltip)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(STATUS_GAP))
                            .child(
                                div()
                                    .w(px(STATUS_SLOT))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::FileText)
                                            .size(px(crate::sidebar::SIDEBAR_NAV_ICON_SIZE)),
                                    ),
                            )
                            .child(briefing_label),
                    )
                    .on_click(move |_, window, cx| on_open(window, cx))
                    .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                        if !event.is_held
                            && !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                            keyboard_open(window, cx);
                        }
                    }),
            )
        })
        .into_any_element()
}

fn away_icon() -> Icon {
    Icon::default()
        .path("icons/moon.svg")
        .size(px(crate::sidebar::SIDEBAR_NAV_ICON_SIZE))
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
