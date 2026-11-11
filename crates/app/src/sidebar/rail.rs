use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement, Styled, WeakEntity, div, prelude::*, px,
    uniform_list,
};
use gpui_component::{Icon, IconName};

use super::rows::status_dot;
use super::{Active, Sidebar, SidebarEvent, SidebarProps};
use crate::fixtures::AppSeatStatus;
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, META_SIZE, SEAT_ROW_HEIGHT, SIDEBAR_RAIL_AVATAR_SIZE,
    SIDEBAR_RAIL_BUTTON, SIDEBAR_RAIL_WIDTH,
};

pub(super) fn inbox_button(
    active: bool,
    count: super::InboxCountState,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let (count, label) = match count {
        super::InboxCountState::Ready(count) => (
            if count > 99 {
                "99+".to_owned()
            } else {
                count.to_string()
            },
            format!("Inbox, {count} waiting"),
        ),
        super::InboxCountState::Loading => ("…".to_owned(), "Inbox, loading count".to_owned()),
        super::InboxCountState::Failed => ("?".to_owned(), "Inbox, count unknown".to_owned()),
    };
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            HullRow::new("rail-inbox")
                .selected(active)
                .focusable()
                .size(px(SIDEBAR_RAIL_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .accessibility_label(label.clone())
                .tooltip(label)
                .flex_col()
                .child(
                    Icon::new(IconName::Inbox)
                        .size(px(16.))
                        .text_color(theme.text_muted),
                )
                .child(div().text_size(px(META_SIZE)).child(count))
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                }),
        )
}

pub(super) fn seat_list(
    props: &SidebarProps,
    ring: bool,
    weak: &WeakEntity<Sidebar>,
) -> impl IntoElement {
    let seats = match &props.seats {
        super::SeatList::Ready(seats) => seats.clone(),
        _ => Vec::new(),
    };
    let (selected_seat, rail_index) = (props.selected_seat, props.rail_index);
    let in_seats = props.active == Active::Seat;
    let weak = weak.clone();
    uniform_list("seat-rail", seats.len(), move |range, _window, cx| {
        range
            .map(|index| {
                let seat = &seats[index];
                let selected = selected_seat == Some(index);
                let focused = ring && in_seats && rail_index == index;
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(rail_seat_row(
                        index,
                        seat.status,
                        &seat.name,
                        (selected, focused),
                        &weak,
                        cx,
                    ))
                    .into_any_element()
            })
            .collect::<Vec<AnyElement>>()
    })
    .flex_1()
    .w_full()
}

fn rail_seat_row(
    index: usize,
    status: AppSeatStatus,
    name: &str,
    (selected, keyboard_focused): (bool, bool),
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement + 'static {
    let theme = cx.hull_theme();
    let initial = name
        .chars()
        .find(|character| character.is_alphanumeric())
        .map_or_else(
            || "?".to_owned(),
            |character| character.to_uppercase().collect::<String>(),
        );
    let label = format!("{name}, {} status", status.label().to_lowercase());
    let open = weak.clone();
    HullRow::new(("seat-rail", index))
        .selected(selected || keyboard_focused)
        .focusable()
        .size(px(SIDEBAR_RAIL_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .accessibility_label(label)
        .tooltip(name.to_owned())
        .child(
            div()
                .size(px(SIDEBAR_RAIL_AVATAR_SIZE))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    theme.accent
                } else if keyboard_focused {
                    theme.focus
                } else {
                    theme.border
                })
                .bg(theme.raised)
                .text_size(px(META_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(initial)
                .when(status == AppSeatStatus::Running, |avatar| {
                    avatar.child(
                        div()
                            .absolute()
                            .right(px(0.))
                            .bottom(px(0.))
                            .child(status_dot(status, cx)),
                    )
                }),
        )
        .on_click(move |_, _, cx| Sidebar::send(&open, SidebarEvent::OpenSeat(index), cx))
}
