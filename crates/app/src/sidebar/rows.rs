use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, WeakEntity,
    Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};

use super::{Sidebar, SidebarEvent, SidebarProps};
use crate::away::footer::{AwayFooterLayout, AwayFooterState};
use crate::decisions::InboxCountState;
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, ICON_SIZE, META_SIZE, PROJECT_LIST_ROW_HEIGHT,
    SIDEBAR_NAV_ICON_SIZE, SIDEBAR_NAV_ROW_HEIGHT, SIDEBAR_RAIL_BUTTON, SIDEBAR_ROW_PAD_X,
    SIDEBAR_STATUS_GAP, SIDEBAR_STATUS_SLOT, spacing,
};

pub(super) fn hull_chat_row(
    window: &mut Window,
    cx: &mut Context<Sidebar>,
    compact: bool,
    props: &SidebarProps,
    weak: &WeakEntity<Sidebar>,
) -> AnyElement {
    let theme = cx.hull_theme();
    let id = if compact {
        "rail-hull-conversation"
    } else {
        "sidebar-hull-conversation"
    };
    let focus = window
        .use_keyed_state(format!("{id}-focus"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let (click, keyboard) = (weak.clone(), weak.clone());
    let unread = props.chat_unread;
    let label = if unread {
        "Hull conversation, unread response"
    } else {
        "Hull conversation"
    };
    let mut row = HullRow::new(id)
        .selected(props.active == super::Active::HullChat)
        .track_focus(&focus)
        .focusable()
        .relative()
        .items_center()
        .gap(px(SIDEBAR_STATUS_GAP))
        .text_size(px(BODY_SIZE))
        .accessibility_label(label)
        .on_click(move |_, _, cx| Sidebar::send(&click, SidebarEvent::OpenHullChat, cx));
    row = if compact {
        row.size(px(SIDEBAR_RAIL_BUTTON))
            .justify_center()
            .tooltip(label)
    } else {
        row.w_full()
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .px(px(SIDEBAR_ROW_PAD_X))
    };
    row = row.child(
        div()
            .w(px(SIDEBAR_STATUS_SLOT))
            .flex()
            .justify_center()
            .child(
                Icon::new(gpui_kit::assets::IconName::MessageCircle)
                    .size(px(if compact {
                        ICON_SIZE
                    } else {
                        SIDEBAR_NAV_ICON_SIZE
                    }))
                    .text_color(theme.text_muted),
            ),
    );
    if !compact {
        row = row.child("Hull").child(div().flex_1());
    }
    if unread {
        row = row.child(
            div()
                .size(px(crate::theme::STATUS_DOT_SIZE))
                .rounded_full()
                .bg(theme.accent)
                .when(compact, |dot| {
                    dot.absolute().top(px(spacing::XXS)).right(px(spacing::XXS))
                }),
        );
    }
    div()
        .debug_selector(|| id.to_owned())
        .w_full()
        .flex()
        .flex_shrink_0()
        .justify_center()
        .on_key_down(move |event, window, cx| {
            if !event.is_held
                && matches!(event.keystroke.key.as_str(), "enter" | "return" | "space")
            {
                Sidebar::send(&keyboard, SidebarEvent::OpenHullChat, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        })
        .child(row)
        .into_any_element()
}

/// Fixed Inbox entry above the project list. Dispatches the same action as the palette so every
/// path into the Inbox shares one handler.
pub(super) fn inbox_row(active: bool, count: InboxCountState, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    let (trailing, color, label) = match count {
        InboxCountState::Ready(count) => (
            count.to_string(),
            theme.text_muted,
            format!("Inbox, {count} waiting"),
        ),
        InboxCountState::Loading => (
            "…".to_owned(),
            theme.text_muted,
            "Inbox, loading count".to_owned(),
        ),
        InboxCountState::Failed => (
            "Unknown".to_owned(),
            theme.status_waiting,
            "Inbox, count unknown".to_owned(),
        ),
    };
    HullRow::new("sidebar-inbox")
        .selected(active)
        .h(px(SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(SIDEBAR_ROW_PAD_X))
        .py_0()
        .text_size(px(BODY_SIZE))
        .accessibility_label(label)
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
        })
        .child(
            h_flex()
                .h(px(SIDEBAR_NAV_ROW_HEIGHT))
                .gap(px(SIDEBAR_STATUS_GAP))
                .child(nav_icon(IconName::Inbox, theme.text_muted))
                .child("Inbox")
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(color)
                        .child(trailing),
                ),
        )
}

fn nav_icon(icon: IconName, color: impl Into<gpui::Hsla>) -> impl IntoElement {
    div()
        .w(px(SIDEBAR_STATUS_SLOT))
        .flex()
        .justify_center()
        .child(
            Icon::new(icon)
                .size(px(SIDEBAR_NAV_ICON_SIZE))
                .text_color(color),
        )
}

pub(super) fn settings_row(
    active: bool,
    compact: bool,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let weak = weak.clone();
    let row = HullRow::new(if compact {
        "rail-settings"
    } else {
        "sidebar-settings"
    })
    .selected(active)
    .accessibility_label("Settings and shortcuts")
    .on_click(move |_, _, cx| Sidebar::send(&weak, SidebarEvent::OpenSettings, cx));
    if compact {
        let icon = Icon::new(IconName::Settings)
            .size(px(ICON_SIZE))
            .text_color(theme.text_muted);
        return div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                row.focusable()
                    .size(px(SIDEBAR_RAIL_BUTTON))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip("Settings and shortcuts")
                    .child(icon),
            )
            .into_any_element();
    }
    row.h(px(36.))
        .w_full()
        .items_center()
        .px(px(SIDEBAR_ROW_PAD_X))
        .text_size(px(BODY_SIZE))
        .child(
            h_flex()
                .h(px(28.))
                .gap(px(SIDEBAR_STATUS_GAP))
                .child(nav_icon(IconName::Settings, theme.text_muted))
                .child("Settings"),
        )
        .into_any_element()
}

pub(super) fn away_footer(
    state: AwayFooterState,
    layout: AwayFooterLayout,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let toggle = weak.clone();
    let open = weak.clone();
    crate::away::footer::render(
        state,
        layout,
        move |checked, _, cx| Sidebar::send(&toggle, SidebarEvent::SetAway(*checked), cx),
        move |_, cx| Sidebar::send(&open, SidebarEvent::ShowAwayBriefing, cx),
        cx,
    )
}

pub(crate) fn status_dot(
    status: crate::fixtures::AppSeatStatus,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(status, theme.increase_contrast))
}
