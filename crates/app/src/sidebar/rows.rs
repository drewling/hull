use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};

use super::{Sidebar, SidebarEvent, SidebarProps, rail};
use crate::away::footer::AwayFooterState;
use crate::decisions::InboxCountState;
use crate::hull_row::HullRow;
use crate::sidebar::{
    PROJECT_LIST_ROW_HEIGHT, SIDEBAR_NAV_ICON_SIZE, SIDEBAR_NAV_ROW_HEIGHT, SIDEBAR_ROW_PAD_X,
    SIDEBAR_STATUS_GAP, SIDEBAR_STATUS_SLOT,
};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_RADIUS, ICON_SIZE, META_SIZE, spacing,
};

gpui::actions!(hull_sidebar_chat, [OpenHullChat]);

pub(crate) fn chat_row_bindings() -> [gpui::KeyBinding; 3] {
    [
        gpui::KeyBinding::new("enter", OpenHullChat, Some("HullChatRow")),
        gpui::KeyBinding::new("return", OpenHullChat, Some("HullChatRow")),
        gpui::KeyBinding::new("space", OpenHullChat, Some("HullChatRow")),
    ]
}

pub(super) fn hull_chat_row(
    window: &mut Window,
    cx: &mut Context<Sidebar>,
    compact: bool,
    props: &SidebarProps,
    weak: &WeakEntity<Sidebar>,
) -> AnyElement {
    let id = if compact {
        "rail-hull-conversation"
    } else {
        "sidebar-hull-conversation"
    };
    let focus = window
        .use_keyed_state(format!("{id}-focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let label = if props.chat_unread {
        "Hull conversation, unread response"
    } else {
        "Hull conversation"
    };
    let (click, keyboard) = (weak.clone(), weak.clone());
    let mut row = hull_chat_button(
        compact,
        props.active == super::Active::HullChat,
        label,
        &focus,
        cx,
    );
    row = row.on_click(move |_, _, cx| Sidebar::send(&click, SidebarEvent::OpenHullChat, cx));
    if props.chat_unread {
        row = row.child(unread_chat_dot(compact, cx));
    }
    div()
        .debug_selector(|| id.to_owned())
        .key_context("HullChatRow")
        .w_full()
        .flex()
        .flex_shrink_0()
        .justify_center()
        .on_action(move |_: &OpenHullChat, window, cx| {
            Sidebar::send(&keyboard, SidebarEvent::OpenHullChat, cx);
            window.prevent_default();
        })
        .child(row)
        .into_any_element()
}

fn hull_chat_button(
    compact: bool,
    selected: bool,
    label: &'static str,
    focus: &gpui::FocusHandle,
    cx: &gpui::App,
) -> HullRow {
    let theme = cx.hull_theme();
    let id = if compact {
        "rail-hull-conversation"
    } else {
        "sidebar-hull-conversation"
    };
    let icon = Icon::new(gpui_kit::assets::IconName::MessageCircle)
        .size(px(if compact {
            ICON_SIZE
        } else {
            SIDEBAR_NAV_ICON_SIZE
        }))
        .text_color(theme.text_muted);
    if compact {
        rail::rail_item(id, label, selected, false, icon)
            .track_focus(focus)
            .relative()
    } else {
        HullRow::new(id)
            .selected(selected)
            .track_focus(focus)
            .focusable()
            .relative()
            .items_center()
            .gap(px(SIDEBAR_STATUS_GAP))
            .text_size(px(BODY_SIZE))
            .accessibility_label(label)
            .w_full()
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .px(px(SIDEBAR_ROW_PAD_X))
            .rounded(px(CONTROL_RADIUS))
            .child(
                div()
                    .w(px(SIDEBAR_STATUS_SLOT))
                    .flex()
                    .justify_center()
                    .child(icon),
            )
            .child("Hull")
            .child(div().flex_1())
    }
}

fn unread_chat_dot(compact: bool, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    div()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .rounded_full()
        .bg(theme.accent)
        .when(compact, |dot| {
            dot.absolute().top(px(spacing::XXS)).right(px(spacing::XXS))
        })
}

/// Fixed Inbox entry above the project list. Dispatches the same action as the palette so every
/// path into the Inbox shares one handler.
pub(super) fn inbox_row(active: bool, count: InboxCountState, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    let unknown = count == InboxCountState::Failed;
    let trailing = if unknown {
        Some(("Unknown".to_owned(), theme.status_waiting))
    } else {
        match count {
            InboxCountState::Ready(count) if count > 0 => {
                Some((count.to_string(), theme.text_muted))
            }
            _ => None,
        }
    };
    HullRow::new("sidebar-inbox")
        .selected(active)
        .h(px(SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(SIDEBAR_ROW_PAD_X))
        .py_0()
        .rounded(px(CONTROL_RADIUS))
        .text_size(px(BODY_SIZE))
        .accessibility_label(if unknown {
            "Inbox, count unknown"
        } else {
            "Inbox"
        })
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
                .when_some(trailing, |row, (text, color)| {
                    row.child(div().text_size(px(META_SIZE)).text_color(color).child(text))
                }),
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
    focus: Option<&FocusHandle>,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let weak = weak.clone();
    if compact {
        let mut item = rail::rail_item(
            "rail-settings",
            "Settings and shortcuts",
            active,
            false,
            Icon::new(IconName::Settings)
                .size(px(ICON_SIZE))
                .text_color(theme.text_muted),
        )
        .on_click(move |_, _, cx| Sidebar::send(&weak, SidebarEvent::OpenSettings, cx));
        if let Some(focus) = focus {
            item = item.track_focus(focus);
        }
        return div()
            .w_full()
            .flex()
            .justify_center()
            .child(item)
            .into_any_element();
    }
    let row = HullRow::new("sidebar-settings")
        .selected(active)
        .accessibility_label("Settings and shortcuts")
        .on_click(move |_, _, cx| Sidebar::send(&weak, SidebarEvent::OpenSettings, cx));
    row.h(px(SIDEBAR_NAV_ROW_HEIGHT))
        .w_full()
        .items_center()
        .px(px(SIDEBAR_ROW_PAD_X))
        .rounded(px(CONTROL_RADIUS))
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
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> impl IntoElement {
    let toggle = weak.clone();
    let open = weak.clone();
    crate::away::footer::render(
        state,
        move |checked, _, cx| Sidebar::send(&toggle, SidebarEvent::SetAway(*checked), cx),
        move |_, cx| Sidebar::send(&open, SidebarEvent::ShowAwayBriefing, cx),
        cx,
    )
    .into_any_element()
}

pub(crate) fn status_dot(
    status: crate::view_model::AppSeatStatus,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(status, theme.increase_contrast))
}
