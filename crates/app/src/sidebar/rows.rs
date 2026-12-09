use gpui::StatefulInteractiveElement as _;
use gpui::{
    Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Styled, WeakEntity, Window,
    div, px,
};
use gpui_component::{Icon, IconName};

use super::nav::{Morph, NavItem};
use super::{Sidebar, SidebarEvent, SidebarProps};
use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
use crate::decisions::InboxCountState;
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT_SM, META_SIZE, spacing};

/// Slot heights of each entry in the rail and when expanded; see `NavItem`.
const CHAT_SLOTS: (f32, f32) = (32.0, 28.0);
const INBOX_SLOTS: (f32, f32) = (40.0, 28.0);
/// The Away, Briefing and Settings rows share one size.
const FOOTER_SLOTS: (f32, f32) = (32.0, 36.0);

pub(super) fn hull_chat_row(
    window: &mut Window,
    cx: &mut gpui::Context<Sidebar>,
    morph: Morph,
    props: &SidebarProps,
    weak: &WeakEntity<Sidebar>,
) -> Div {
    let id = "sidebar-hull-conversation";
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
    let mut item = NavItem::new(
        id,
        Icon::new(gpui_kit::assets::IconName::MessageCircle),
        "Hull",
        morph,
        CHAT_SLOTS,
        CHAT_SLOTS.1,
    )
    .selected(props.active == super::Active::HullChat)
    .icon_color(cx.hull_theme().text_muted)
    .accessibility_label(label)
    .tooltip(label)
    .focus(&focus)
    .on_click(move |_, cx| Sidebar::send(&click, SidebarEvent::OpenHullChat, cx));
    if props.chat_unread {
        item = item.badge(
            div()
                .debug_selector(|| "hull-unread-dot".to_owned())
                .size(px(crate::theme::STATUS_DOT_SIZE))
                .rounded_full()
                .bg(cx.hull_theme().accent),
            true,
        );
    }
    item.render()
        .debug_selector(|| id.to_owned())
        .on_key_down(move |event, window, cx| {
            if !event.is_held
                && matches!(event.keystroke.key.as_str(), "enter" | "return" | "space")
            {
                Sidebar::send(&keyboard, SidebarEvent::OpenHullChat, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        })
}

/// Fixed Inbox entry above the project list. Dispatches the same action as the palette so every
/// path into the Inbox shares one handler.
pub(super) fn inbox_row(
    active: bool,
    count: InboxCountState,
    morph: Morph,
    focus: &FocusHandle,
    cx: &gpui::App,
) -> Div {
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
    let mut item = NavItem::new(
        "sidebar-inbox",
        Icon::new(IconName::Inbox),
        "Inbox",
        morph,
        INBOX_SLOTS,
        INBOX_SLOTS.1,
    )
    .selected(active)
    .icon_color(theme.text_muted)
    .accessibility_label(if unknown {
        "Inbox, count unknown"
    } else {
        "Inbox"
    })
    .focus(focus)
    .on_click(|window, cx| {
        window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
    });
    if let Some((text, color)) = trailing {
        // Align the count with project rows, which reserve space for their actions.
        item = item.trailing(
            div().text_size(px(META_SIZE)).text_color(color).child(text),
            CONTROL_HEIGHT_SM + spacing::XXXS * 1.5,
        );
    }
    item.render()
}

pub(super) fn settings_row(
    active: bool,
    morph: Morph,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> Div {
    let weak = weak.clone();
    NavItem::new(
        "sidebar-settings",
        Icon::new(IconName::Settings),
        "Settings",
        morph,
        FOOTER_SLOTS,
        FOOTER_SLOTS.1,
    )
    .selected(active)
    .icon_color(cx.hull_theme().text_muted)
    .accessibility_label("Settings and shortcuts")
    .tooltip("Settings and shortcuts")
    .focus(focus)
    .on_click(move |_, cx| Sidebar::send(&weak, SidebarEvent::OpenSettings, cx))
    .render()
}

/// The Away entry: a button in the rail, a labelled row with the switch when expanded.
pub(super) fn away_row(
    state: AwayFooterState,
    morph: Morph,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> Div {
    let theme = cx.hull_theme();
    let status = state.status;
    let checked = status == AwayFooterStatus::Away;
    let disabled =
        state.busy || !matches!(status, AwayFooterStatus::Present | AwayFooterStatus::Away);
    let label = status.accessible_label();
    let (toggle, rail_toggle) = (weak.clone(), weak.clone());
    let switch = crate::components::toggle("away-mode", checked, disabled, cx)
        .accessibility_label(label)
        .on_change(move |checked, _, _, cx| {
            Sidebar::send(&toggle, SidebarEvent::SetAway(checked), cx);
        });
    let switch = div()
        .id("away-mode-switch")
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(status.tooltip()).build(window, cx)
        })
        .child(switch);
    let mut item = NavItem::new(
        "sidebar-away",
        Icon::default().path("icons/moon.svg"),
        "I'm away",
        morph,
        FOOTER_SLOTS,
        FOOTER_SLOTS.1,
    )
    .selected(checked)
    .icon_color(if checked {
        theme.accent
    } else {
        theme.text_muted
    })
    .accessibility_label(label)
    .tooltip(if checked {
        "Away is on. Click to return."
    } else {
        status.tooltip()
    })
    .focus(focus)
    .trailing(switch, spacing::SM)
    .rail_only_action();
    if checked {
        item = item.label_color(theme.accent).badge(
            div()
                .size(px(crate::theme::STATUS_DOT_SIZE))
                .rounded_full()
                .bg(theme.accent),
            false,
        );
    }
    if !disabled {
        item = item.on_click(move |_, cx| {
            Sidebar::send(&rail_toggle, SidebarEvent::SetAway(!checked), cx);
        });
    }
    item.render()
}

/// The reopen-briefing entry under the Away row, shown only while a briefing exists.
pub(super) fn briefing_row(
    state: AwayBriefingState,
    morph: Morph,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    cx: &gpui::App,
) -> Option<Div> {
    if state == AwayBriefingState::Hidden {
        return None;
    }
    let (label, accessibility_label, tooltip) = crate::away::footer::briefing_copy();
    let open = weak.clone();
    Some(
        NavItem::new(
            "away-briefing-reopen",
            Icon::new(IconName::FileText),
            label,
            morph,
            FOOTER_SLOTS,
            FOOTER_SLOTS.1,
        )
        .icon_color(cx.hull_theme().text_muted)
        .accessibility_label(accessibility_label)
        .tooltip(tooltip)
        .focus(focus)
        .on_click(move |_, cx| Sidebar::send(&open, SidebarEvent::ShowAwayBriefing, cx))
        .render(),
    )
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
