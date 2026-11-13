use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
use crate::view_model::app_seat_status_for_view;
#[cfg(test)]
use gpui::InteractiveElement;
use gpui::{
    AnyElement, Context, ElementId, FocusHandle, FontWeight, IntoElement, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, IconName};

use super::rows::status_dot;
use super::{Active, RailFocusHandles, Sidebar, SidebarEvent, SidebarProps};
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, CONTROL_RADIUS, ICON_SIZE, META_SIZE, SEAT_ROW_HEIGHT,
    SIDEBAR_RAIL_AVATAR_SIZE, SIDEBAR_RAIL_BUTTON, SIDEBAR_RAIL_WIDTH, spacing,
};
use crate::view_model::AppSeatStatus;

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
        .h(px(SEAT_ROW_HEIGHT))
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
    let initials = seat_initials(
        &seats
            .iter()
            .map(|seat| seat.display_name.as_str())
            .collect::<Vec<_>>(),
    );
    let focus_handles = seats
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
        .collect::<Vec<_>>();
    let rows = seats
        .iter()
        .zip(focus_handles.iter().zip(initials.iter()))
        .enumerate()
        .map(|(index, (seat, (focus, initials)))| {
            let selected = selected_seat == Some(seat.seat);
            let focused = ring && in_seats && rail_index == index;
            let focus = focus.clone();
            if focus.is_focused(window) {
                scroll.scroll_to_item(index);
            }
            let row = div()
                .id(format!("rail-seat-wrapper-{index}"))
                .w_full()
                .flex()
                .justify_center()
                .child(rail_seat_row(
                    (seat, initials),
                    selected,
                    focused,
                    &focus,
                    context,
                ));
            #[cfg(test)]
            let row = if index + 1 == seats.len() {
                row.debug_selector(|| "rail-seat-last".to_owned())
            } else if focus.is_focused(window) {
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
        .w_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .tab_stop(false)
        .children(rows);
    #[cfg(test)]
    let list = list.debug_selector(|| "seat-rail-list".to_owned());
    (list.into_any_element(), focus_handles)
}

/// One or two letters per seat for the compact rail. Seats that share a first letter each add
/// the first letter where their names differ, so Reviewer and Researcher read "Rv" and "Rs".
pub(super) fn seat_initials(names: &[&str]) -> Vec<String> {
    let letters = names
        .iter()
        .map(|name| {
            name.chars()
                .filter(|character| character.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<Vec<char>>()
        })
        .collect::<Vec<_>>();
    letters
        .iter()
        .map(|own| {
            let Some(first) = own.first() else {
                return "?".to_owned();
            };
            let group = letters
                .iter()
                .filter(|other| other.first() == Some(first))
                .collect::<Vec<_>>();
            let first_upper = first.to_uppercase().collect::<String>();
            if group.len() == 1 {
                return first_upper;
            }
            let distinguishing = (1..own.len()).find(|&index| {
                let at_index = group
                    .iter()
                    .map(|member| member.get(index))
                    .collect::<Vec<_>>();
                at_index.iter().all(Option::is_some)
                    && at_index
                        .iter()
                        .enumerate()
                        .all(|(position, letter)| !at_index[..position].contains(letter))
            });
            let second = distinguishing.or_else(|| (own.len() > 1).then_some(1));
            second
                .and_then(|index| own.get(index))
                .map_or(first_upper.clone(), |letter| {
                    format!("{first_upper}{letter}")
                })
        })
        .collect()
}

pub(super) fn seat_avatar(
    seat: (&hull_core::SeatView, &str),
    size: f32,
    selected: bool,
    keyboard_focused: bool,
    cx: &gpui::App,
) -> impl IntoElement + 'static {
    let theme = cx.hull_theme();
    let (seat, initial) = seat;
    let initial = initial.to_owned();
    let status = app_seat_status_for_view(seat);

    div()
        .size(px(size))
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
        })
}

fn rail_seat_row(
    seat: (&hull_core::SeatView, &str),
    selected: bool,
    keyboard_focused: bool,
    focus: &FocusHandle,
    cx: &Context<Sidebar>,
) -> impl IntoElement + 'static {
    let initials = seat.1;
    let seat = seat.0;
    let name = seat.display_name.as_str();
    let status = app_seat_status_for_view(seat);
    let seat_id = seat.seat;
    let label = format!("{name}, {} status", status.label().to_lowercase());
    let open = cx.weak_entity();
    rail_item(
        format!("seat-rail-{seat_id}"),
        label,
        selected || keyboard_focused,
        keyboard_focused,
        seat_avatar(
            (seat, initials),
            SIDEBAR_RAIL_AVATAR_SIZE,
            selected,
            keyboard_focused,
            cx,
        ),
    )
    .track_focus(focus)
    .tooltip(name.to_owned())
    .on_click(move |_, _, cx| Sidebar::send(&open, SidebarEvent::OpenSeat(seat_id), cx))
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
