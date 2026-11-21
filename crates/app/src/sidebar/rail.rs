use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
use crate::view_model::app_seat_status_for_view;
#[cfg(test)]
use gpui::InteractiveElement;
use gpui::{
    AnyElement, Context, ElementId, FocusHandle, IntoElement, ParentElement, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName};
use std::collections::HashMap;

use super::rows::status_dot;
use super::{Active, RailFocusHandles, Sidebar, SidebarEvent, SidebarProps};
use crate::hull_row::HullRow;
use crate::sidebar::{SEAT_ROW_HEIGHT, SIDEBAR_RAIL_WIDTH};
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS, ICON_SIZE, LABEL_SIZE, spacing};
use crate::view_model::AppSeatStatus;

const SIDEBAR_RAIL_BUTTON: f32 = 32.0;
const SIDEBAR_RAIL_AVATAR_SIZE: f32 = 24.0;
/// Seat symbols draw at 14px inside their 20px (list) or 24px (rail) slot, as in the FigCraft frames.
const SEAT_SYMBOL_SIZE: f32 = 14.0;

#[cfg(test)]
mod tests;

pub(super) fn rail_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    keyboard_focused: bool,
    child: impl IntoElement,
) -> HullRow {
    let label = label.into();
    HullRow::new(id)
        .selected(selected)
        .keyboard_focused(keyboard_focused)
        .focusable()
        .size(px(SIDEBAR_RAIL_BUTTON))
        .rounded(px(CONTROL_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .accessibility_label(label.clone())
        .tooltip(label)
        .child(child)
}

pub(super) fn inbox_button(active: bool, focus: &FocusHandle, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .h(px(SEAT_ROW_HEIGHT + spacing::XXS))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            rail_item(
                "rail-inbox",
                "Inbox",
                active,
                false,
                Icon::new(IconName::Inbox)
                    .size(px(16.))
                    .text_color(theme.text_muted),
            )
            .track_focus(focus)
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
            }),
        )
}

fn seat_focus_handles(
    seats: &[hull_core::SeatView],
    window: &mut Window,
    context: &mut Context<Sidebar>,
) -> Vec<FocusHandle> {
    seats
        .iter()
        .map(|seat| {
            window
                .use_keyed_state(
                    format!("seat-rail-{}-focus", seat.seat),
                    context,
                    |_, cx| cx.focus_handle().tab_stop(true),
                )
                .read(context)
                .clone()
        })
        .collect()
}

pub(super) fn seat_list(
    props: &SidebarProps,
    ring: bool,
    scroll: &ScrollHandle,
    window: &mut Window,
    context: &mut Context<Sidebar>,
) -> (AnyElement, Vec<FocusHandle>) {
    let seats = match &props.seats {
        super::SeatList::Ready(seats) => seats.clone(),
        _ => Vec::new(),
    };
    let (selected_seat, rail_index) = (props.selected_seat, props.rail_index);
    let in_seats = props.active == Active::Seat;
    let collision_ordinals = seat_symbol_collision_ordinals(&seats);
    let focus_handles = seat_focus_handles(&seats, window, context);
    let rows = seats
        .iter()
        .zip(focus_handles.iter())
        .enumerate()
        .map(|(index, (seat, focus))| {
            let selected = selected_seat == Some(seat.seat);
            let focused = ring && in_seats && rail_index == index;
            let focus = focus.clone();
            let is_focused = focus.is_focused(window);
            if is_focused {
                scroll.scroll_to_item(index);
            }
            let row_state = RailSeatRowState {
                selected,
                keyboard_focused: focused,
                focus,
                collision_ordinal: collision_ordinals.get(&seat.seat).copied(),
            };
            let row = div()
                .id(format!("rail-seat-wrapper-{index}"))
                .w_full()
                .flex()
                .justify_center()
                .child(rail_seat_row(seat, &row_state, context));
            #[cfg(test)]
            let row = if index + 1 == seats.len() {
                row.debug_selector(|| "rail-seat-last".to_owned())
            } else if is_focused {
                row.debug_selector(|| "focused-rail-seat".to_owned())
            } else {
                row
            };
            row.into_any_element()
        })
        .collect::<Vec<AnyElement>>();
    let list = div()
        .id("seat-rail-list")
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .w_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .tab_stop(false)
        .children(rows);
    #[cfg(test)]
    let list = list.debug_selector(|| "seat-rail-list".to_owned());
    (list.into_any_element(), focus_handles)
}

/// Renders a seat symbol, a list-local collision ordinal when needed, and the running dot.
/// The containing row retains SeatId selection, keyboard focus, tooltip, and accessibility identity.
pub(super) fn seat_avatar(
    seat: &hull_core::SeatView,
    size: f32,
    collision_ordinal: Option<usize>,
    cx: &gpui::App,
) -> impl IntoElement + 'static {
    let theme = cx.hull_theme();
    let (path, tone) = crate::seat_symbol::seat_symbol(seat.seat);
    let status = app_seat_status_for_view(seat);
    #[cfg(test)]
    let test_ordinal = collision_ordinal.unwrap_or_default();

    let symbol = div()
        .size(px(SEAT_SYMBOL_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .child(
            gpui::svg()
                .path(path)
                .size(px(SEAT_SYMBOL_SIZE))
                .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
        );
    #[cfg(test)]
    let symbol = symbol.debug_selector(move || format!("seat-avatar-symbol-{test_ordinal}"));

    div()
        .size(px(size))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(symbol)
        .when(status == AppSeatStatus::Running, |avatar| {
            let running_dot = div()
                .absolute()
                .right(px(0.))
                .bottom(px(0.))
                .child(status_dot(status, cx));
            #[cfg(test)]
            let running_dot = running_dot
                .debug_selector(move || format!("seat-avatar-running-dot-{test_ordinal}"));
            avatar.child(running_dot)
        })
        .when_some(collision_ordinal, |avatar, ordinal| {
            // Keep exact ordinals; only three-digit labels use the smaller fallback.
            let badge_text_size = match ordinal {
                0..10 => LABEL_SIZE,
                10..100 => LABEL_SIZE - spacing::XXXS,
                _ => LABEL_SIZE - spacing::XXS + spacing::XXXS / 2.,
            };
            let badge = div()
                .absolute()
                .top(px(-spacing::XXS))
                .right(px(-spacing::SM))
                .min_w(px(spacing::SM))
                .h(px(spacing::SM))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.text)
                .text_size(px(badge_text_size))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.surface)
                .child(ordinal.to_string());
            #[cfg(test)]
            let badge = badge.debug_selector(move || format!("seat-avatar-badge-{test_ordinal}"));
            avatar.child(badge)
        })
}

struct RailSeatRowState {
    selected: bool,
    keyboard_focused: bool,
    focus: FocusHandle,
    collision_ordinal: Option<usize>,
}

/// Assigns display-only ordinals to equal symbol-and-tone pairs in this loaded seat list.
/// SeatId order makes the list-local labels deterministic without treating them as identity.
fn seat_symbol_collision_ordinals(
    seats: &[hull_core::SeatView],
) -> HashMap<hull_core::SeatId, usize> {
    let mut groups = HashMap::<(String, usize), Vec<hull_core::SeatId>>::new();
    for seat in seats {
        groups
            .entry(crate::seat_symbol::seat_symbol(seat.seat))
            .or_default()
            .push(seat.seat);
    }

    let mut ordinals = HashMap::new();
    for mut group in groups.into_values().filter(|group| group.len() > 1) {
        group.sort_unstable_by_key(|seat| seat.as_uuid().as_u128());
        for (index, seat) in group.into_iter().enumerate() {
            ordinals.insert(seat, index + 1);
        }
    }
    ordinals
}

fn seat_rail_labels(seat: &hull_core::SeatView) -> (String, String) {
    let name = seat.display_name.as_str();
    let status = app_seat_status_for_view(seat);
    (
        format!("{name}, {} status", status.label().to_lowercase()),
        name.to_owned(),
    )
}

fn rail_seat_row(
    seat: &hull_core::SeatView,
    state: &RailSeatRowState,
    cx: &Context<Sidebar>,
) -> impl IntoElement + 'static {
    let seat_id = seat.seat;
    let (label, tooltip) = seat_rail_labels(seat);
    let open = cx.weak_entity();
    let row_open = open.clone();
    let row = rail_item(
        format!("seat-rail-{seat_id}"),
        label,
        state.selected || state.keyboard_focused,
        state.keyboard_focused,
        seat_avatar(seat, SIDEBAR_RAIL_AVATAR_SIZE, state.collision_ordinal, cx),
    )
    .track_focus(&state.focus)
    .tooltip(tooltip)
    .on_click(move |_, _, cx| Sidebar::send(&row_open, SidebarEvent::OpenSeat(seat_id), cx));
    if state.collision_ordinal.is_some() {
        let left_open = open.clone();
        let right_open = open;
        let left_hit = div()
            .id(format!("seat-rail-hit-left-{seat_id}"))
            .absolute()
            .left(px(0.))
            .w(px(spacing::XS))
            .h_full()
            .on_click(move |_, _, cx| {
                Sidebar::send(&left_open, SidebarEvent::OpenSeat(seat_id), cx);
            });
        let right_hit = div()
            .id(format!("seat-rail-hit-right-{seat_id}"))
            .absolute()
            .right(px(0.))
            .w(px(spacing::XS))
            .h_full()
            .on_click(move |_, _, cx| {
                Sidebar::send(&right_open, SidebarEvent::OpenSeat(seat_id), cx);
            });
        // The badge can extend beyond the 32px row surface; transparent edges keep it clickable.
        div()
            .relative()
            .w(px(SIDEBAR_RAIL_WIDTH))
            .h(px(SIDEBAR_RAIL_BUTTON))
            .flex()
            .items_center()
            .justify_center()
            .child(row)
            .child(left_hit)
            .child(right_hit)
            .into_any_element()
    } else {
        row.into_any_element()
    }
}

pub(super) fn footer(
    state: AwayFooterState,
    settings_active: bool,
    weak: &WeakEntity<Sidebar>,
    handles: &RailFocusHandles,
    cx: &gpui::App,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .pb(px(spacing::XS))
        .child(away_footer(state, weak, handles, cx))
        .child(super::rows::settings_row(
            settings_active,
            true,
            Some(&handles.settings),
            weak,
            cx,
        ))
        .into_any_element()
}

fn away_footer(
    state: AwayFooterState,
    weak: &WeakEntity<Sidebar>,
    handles: &RailFocusHandles,
    cx: &gpui::App,
) -> impl IntoElement {
    let footer = div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .child(away_item(state, &handles.away, weak, cx));
    if let Some(briefing) = briefing_item(state.briefing, &handles.briefing, weak, cx) {
        footer.child(briefing)
    } else {
        footer
    }
}

fn away_item(
    state: AwayFooterState,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> HullRow {
    let status = state.status;
    let checked = status == AwayFooterStatus::Away;
    let disabled =
        state.busy || !matches!(status, AwayFooterStatus::Present | AwayFooterStatus::Away);
    let theme = cx.hull_theme();
    let icon = Icon::default()
        .path("icons/moon.svg")
        .size(px(ICON_SIZE))
        .text_color(if checked {
            theme.accent
        } else {
            theme.text_muted
        });
    let mut item = rail_item(
        "rail-away",
        status.accessible_label(),
        checked,
        false,
        div()
            .size(px(SIDEBAR_RAIL_BUTTON))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(icon)
            .when(checked, |icon| {
                icon.child(
                    div()
                        .absolute()
                        .right(px(spacing::XXS))
                        .bottom(px(spacing::XXS))
                        .size(px(crate::theme::STATUS_DOT_SIZE))
                        .rounded_full()
                        .bg(theme.accent),
                )
            }),
    )
    .track_focus(focus)
    .tooltip(if checked {
        "Away is on. Click to return."
    } else {
        status.tooltip()
    });
    if !disabled {
        let toggle = weak.clone();
        item = item.on_click(move |_, _, cx| {
            Sidebar::send(&toggle, SidebarEvent::SetAway(!checked), cx);
        });
    }
    item
}

fn briefing_item(
    state: AwayBriefingState,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    if state == AwayBriefingState::Hidden {
        return None;
    }
    let theme = cx.hull_theme();
    let (_, label, tooltip) =
        crate::away::footer::briefing_copy(state == AwayBriefingState::Failed);
    let open = weak.clone();
    Some(
        div()
            .w(px(SIDEBAR_RAIL_WIDTH))
            .flex()
            .justify_center()
            .child(
                rail_item(
                    "rail-away-briefing",
                    label,
                    false,
                    false,
                    Icon::new(IconName::FileText)
                        .size(px(ICON_SIZE))
                        .text_color(theme.text_muted),
                )
                .track_focus(focus)
                .tooltip(tooltip)
                .on_click(move |_, _, cx| {
                    Sidebar::send(&open, SidebarEvent::ShowAwayBriefing, cx);
                }),
            )
            .into_any_element(),
    )
}
