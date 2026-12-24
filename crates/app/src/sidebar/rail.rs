use crate::view_model::app_seat_status_for_view;
use gpui::{
    AnyElement, Context, ElementId, FocusHandle, IntoElement, ParentElement, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{Active, Sidebar, SidebarEvent, SidebarProps};
use crate::hull_row::HullRow;
// Seat symbols draw at the inline icon size inside their 20px (list) or 24px (rail) slot.
use crate::theme::{ActiveHullTheme as _, CONTROL_RADIUS, ICON_SIZE, spacing};
use crate::view_model::AppSeatStatus;

pub(super) const SIDEBAR_RAIL_BUTTON: f32 = 32.0;

/// Where each seat's icon slot sat in one sidebar layout as it painted, by seat.
pub(super) type SeatSlots = std::rc::Rc<
    std::cell::RefCell<std::collections::HashMap<hull_core::SeatId, gpui::Bounds<gpui::Pixels>>>,
>;

/// How a layout draws its seats' icons: where it records their slots, and whether the sidebar is
/// drawing them moving between layouts, in which case the layout keeps only the empty slot.
#[derive(Clone, Default)]
pub(super) struct SeatIcons {
    pub(super) slots: SeatSlots,
    pub(super) travelling: bool,
}

impl SeatIcons {
    pub(super) fn slot(&self, seat: &hull_core::SeatView, size: f32, cx: &gpui::App) -> gpui::Div {
        let (id, slots) = (seat.seat, self.slots.clone());
        div()
            .relative()
            .size(px(size))
            .flex_none()
            .when(!self.travelling, |slot| {
                slot.child(seat_avatar(seat, size, cx))
            })
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        slots.borrow_mut().insert(id, bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }
}

/// Draws each seat's icon between its slot in the rail and its slot in the list, at `progress`,
/// clipped to the sidebar body. It reads the slots the two layouts recorded earlier in this frame, so
/// it never lags them, and a seat missing from either layout is left to that layout.
pub(super) fn travelling_seat_icons(
    seats: Vec<hull_core::SeatView>,
    rail: SeatSlots,
    list: SeatSlots,
    progress: f32,
) -> impl IntoElement {
    gpui::canvas(
        move |_, window, cx| {
            let (rail, list) = (rail.borrow(), list.borrow());
            seats
                .iter()
                .filter_map(|seat| {
                    let (from, to) = (rail.get(&seat.seat)?, list.get(&seat.seat)?);
                    let at = |from: f32, to: f32| super::nav::lerp(from, to, progress);
                    let origin = gpui::point(
                        px(at(from.origin.x.into(), to.origin.x.into())),
                        px(at(from.origin.y.into(), to.origin.y.into())),
                    );
                    let size = at(from.size.width.into(), to.size.width.into());
                    let mut icon = seat_avatar(seat, size, cx).into_any_element();
                    icon.prepaint_as_root(
                        origin,
                        gpui::size(px(size).into(), px(size).into()),
                        window,
                        cx,
                    );
                    Some(icon)
                })
                .collect::<Vec<_>>()
        },
        |bounds, icons, window, cx| {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                for mut icon in icons {
                    icon.paint(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}
const SIDEBAR_RAIL_AVATAR_SIZE: f32 = 24.0;

pub(super) fn rail_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    keyboard_focused: bool,
    child: impl IntoElement,
) -> HullRow {
    let label = label.into();
    HullRow::sidebar(id)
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
    icons: &SeatIcons,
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
                unread: props.unread_seats.contains(&seat.seat),
            };
            let row = div()
                .id(format!("rail-seat-wrapper-{index}"))
                .w_full()
                .flex()
                .justify_center()
                .child(rail_seat_row(seat, &row_state, icons, context));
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
fn seat_avatar(
    seat: &hull_core::SeatView,
    size: f32,
    cx: &gpui::App,
) -> impl IntoElement + 'static {
    let theme = cx.hull_theme();
    let (path, tone) = crate::seat_symbol::seat_icon(seat.seat, seat.icon.as_deref());
    let status = app_seat_status_for_view(seat);

    let symbol = div()
        .size(px(ICON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .child(
            gpui::svg()
                .path(path)
                .size(px(ICON_SIZE))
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
            avatar.child(super::rows::running_dot(cx))
        })
}

struct RailSeatRowState {
    selected: bool,
    keyboard_focused: bool,
    focus: FocusHandle,
    unread: bool,
}

fn seat_rail_labels(seat: &hull_core::SeatView) -> (String, String) {
    let name = seat.display_name.as_str();
    let status = app_seat_status_for_view(seat);
    (
        format!("{name}, {} status", status.label().to_lowercase()),
        format!("{name} · {}", super::rows::status_word(status)),
    )
}

fn rail_seat_row(
    seat: &hull_core::SeatView,
    state: &RailSeatRowState,
    icons: &SeatIcons,
    cx: &Context<Sidebar>,
) -> impl IntoElement + 'static {
    let seat_id = seat.seat;
    let (mut label, mut tooltip) = seat_rail_labels(seat);
    let unread = state.unread && app_seat_status_for_view(seat) != AppSeatStatus::Running;
    if unread {
        label.push_str(", unread reply");
        tooltip.push_str(" · Unread reply");
    }
    let open = cx.weak_entity();
    rail_item(
        format!("seat-rail-{seat_id}"),
        label,
        state.selected || state.keyboard_focused,
        state.keyboard_focused,
        icons.slot(seat, SIDEBAR_RAIL_AVATAR_SIZE, cx),
    )
    .relative()
    .when(unread, |row| {
        row.child(
            super::rows::unread_dot(cx)
                .absolute()
                .top(px(spacing::XXS))
                .right(px(spacing::XXS)),
        )
    })
    .track_focus(&state.focus)
    .tooltip(tooltip)
    .on_click(move |_, _, cx| Sidebar::send(&open, SidebarEvent::OpenSeat(seat_id), cx))
}
