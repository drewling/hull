use gpui::StatefulInteractiveElement as _;
use gpui::{
    Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Styled, WeakEntity, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName};

use super::nav::{self, Morph, NavItem};
use super::{
    SIDEBAR_TRAILING_BUTTON_INSET, SIDEBAR_TRAILING_INSET, Sidebar, SidebarEvent, SidebarProps,
};
use crate::away::footer::{AwayBriefingState, AwayFooterState, AwayFooterStatus};
use crate::decisions::InboxCountState;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use crate::view_model::AppSeatStatus;
use gpui_component::ActiveTheme as _;
use gpui_kit::base::motion::{ReducedMotion, Transition};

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
            unread_dot(cx).debug_selector(|| "hull-unread-dot".to_owned()),
            true,
        );
    }
    item.render()
        .debug_selector(|| id.to_owned())
        .on_key_down(move |event, window, cx| {
            if crate::components::is_plain_activation(event) {
                Sidebar::send(&keyboard, SidebarEvent::OpenHullChat, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        })
}

/// The status a row's tooltip adds, in the sidebar's words.
pub(super) fn status_word(status: AppSeatStatus) -> &'static str {
    match status {
        AppSeatStatus::Running => "Working",
        status => status.label(),
    }
}

/// Marks a chat, or a closed project holding one, with a reply the user has not seen.
pub(super) fn unread_dot(cx: &gpui::App) -> Div {
    div()
        .flex_none()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .rounded_full()
        .bg(cx.hull_theme().accent)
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
        item = item.trailing(
            div().text_size(px(META_SIZE)).text_color(color).child(text),
            SIDEBAR_TRAILING_INSET,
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
    .trailing(switch, SIDEBAR_TRAILING_INSET)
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

/// Blur in points of the Briefing row at the start of its entrance.
const BRIEFING_BLUR_RADIUS: f32 = 4.;

/// Scale of the Briefing row's visible content at the start of its entrance, like a sheet's 0.97.
const BRIEFING_SCALE: f32 = 0.97;

/// The reopen-briefing entry under the Away row. It eases in and out of the footer: the row grows
/// from nothing while sliding up, fading, sharpening and scaling its content. Away moves up and
/// Settings stays put. A toggle mid-way reverses the motion. Reduce Motion only fades the row.
pub(super) fn briefing_row(
    state: AwayBriefingState,
    morph: Morph,
    focus: &FocusHandle,
    weak: &WeakEntity<Sidebar>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Option<Div> {
    let shown = state != AwayBriefingState::Hidden;
    let tokens = cx.theme().motion_tokens().clone();
    let reduced = cx.reduce_motion();
    let transition = if reduced {
        Transition::new(tokens.duration_fast).reduced_motion(ReducedMotion::Continue)
    } else if shown {
        let (duration, easing) = crate::interaction_motion::smooth();
        Transition::new(duration).ease(move |progress| easing(progress))
    } else {
        let easing = tokens.easing_exit.clone();
        Transition::new(tokens.surface_exit)
            .ease(move |progress| easing.sample(progress).clamp(0., 1.))
    };
    let presence = gpui_kit::base::motion::transition(
        "sidebar-briefing-presence",
        f32::from(u8::from(shown)),
        transition,
        window,
        cx,
    )
    .clamp(0., 1.);
    if presence <= 0. && !shown {
        return None;
    }
    let (travel, grown) = if reduced {
        (gpui::px(0.), 1.)
    } else {
        (
            tokens.distance_medium.to_pixels(window.rem_size()),
            presence,
        )
    };
    let (label, accessibility_label, tooltip) = crate::away::footer::briefing_copy();
    let mut item = NavItem::new(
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
    .content_scale(nav::lerp(BRIEFING_SCALE, 1., grown))
    .focus(focus);
    if shown {
        let (open, clear) = (weak.clone(), weak.clone());
        let button = crate::components::action_button(
            "away-briefing-clear",
            crate::components::ActionVariant::QuietIcon,
            crate::components::ActionSize::Small,
        );
        item = item
            .on_click(move |_, cx| Sidebar::send(&open, SidebarEvent::ShowAwayBriefing, cx))
            .trailing(
                super::row_button(button, cx.hull_theme().on_sidebar().selected, cx)
                    .icon(IconName::Close)
                    .tooltip("Clear briefing")
                    .accessibility_label("Clear briefing")
                    .on_click(move |_, _, cx| {
                        Sidebar::send(&clear, SidebarEvent::ClearAwayBriefing, cx);
                        cx.stop_propagation();
                    }),
                SIDEBAR_TRAILING_BUTTON_INSET,
            );
    }
    let height = nav::lerp(FOOTER_SLOTS.0, FOOTER_SLOTS.1, morph.progress);
    Some(
        div()
            .debug_selector(|| "away-briefing-row".to_owned())
            .w_full()
            .flex_none()
            .overflow_hidden()
            .h(px(height * grown))
            // The footer's gap grows in with the row.
            .mt(px(-spacing::XXS * (1. - grown)))
            .opacity(presence)
            .child(
                div()
                    .relative()
                    .top(travel * (1. - presence))
                    .child(item.render())
                    .when(!reduced, |row| {
                        row.child(crate::composer_pill::control_glass::entrance_blur(
                            "sidebar-briefing-blur".to_owned(),
                            1. - presence,
                            BRIEFING_BLUR_RADIUS,
                        ))
                    }),
            ),
    )
}

pub(super) fn running_dot(cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .absolute()
        .right(px(0.))
        .bottom(px(0.))
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme.status_mark_color(AppSeatStatus::Running, theme.increase_contrast))
}
