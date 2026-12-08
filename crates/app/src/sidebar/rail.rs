use crate::view_model::app_seat_status_for_view;
use gpui::{
    AnyElement, Context, ElementId, FocusHandle, IntoElement, ParentElement, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::rows::status_dot;
use super::{Active, Sidebar, SidebarEvent, SidebarProps};
use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS, spacing};
use crate::view_model::AppSeatStatus;

const SIDEBAR_RAIL_BUTTON: f32 = 32.0;
const SIDEBAR_RAIL_AVATAR_SIZE: f32 = 24.0;
/// Seat symbols draw at 14px inside their 20px (list) or 24px (rail) slot, as in the FigCraft frames.
const SEAT_SYMBOL_SIZE: f32 = 14.0;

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

/// Renders a seat symbol and the running dot.
/// The containing row retains SeatId selection, keyboard focus, tooltip, and accessibility identity.
pub(super) fn seat_avatar(
    seat: &hull_core::SeatView,
    size: f32,
    cx: &gpui::App,
) -> impl IntoElement + 'static {
    let theme = cx.hull_theme();
    let (path, tone) = crate::seat_symbol::seat_icon(seat.seat, seat.icon.as_deref());
    let status = app_seat_status_for_view(seat);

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
    div()
        .size(px(size))
        .flex_none()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(symbol)
        .when(status == AppSeatStatus::Running, |avatar| {
            avatar.child(
                div()
                    .absolute()
                    .right(px(0.))
                    .bottom(px(0.))
                    .child(status_dot(status, cx)),
            )
        })
}

struct RailSeatRowState {
    selected: bool,
    keyboard_focused: bool,
    focus: FocusHandle,
}

fn seat_rail_labels(seat: &hull_core::SeatView) -> (String, String) {
    let name = seat.display_name.as_str();
    let status = app_seat_status_for_view(seat);
    (
        format!("{name}, {} status", status.label().to_lowercase()),
        format!("{name} · {}", status.label()),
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
    rail_item(
        format!("seat-rail-{seat_id}"),
        label,
        state.selected || state.keyboard_focused,
        state.keyboard_focused,
        seat_avatar(seat, SIDEBAR_RAIL_AVATAR_SIZE, cx),
    )
    .track_focus(&state.focus)
    .tooltip(tooltip)
    .on_click(move |_, _, cx| Sidebar::send(&open, SidebarEvent::OpenSeat(seat_id), cx))
}
