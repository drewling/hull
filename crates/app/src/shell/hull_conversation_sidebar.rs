use super::*;
use crate::theme::ActiveHullTheme as _;

pub(super) fn row(
    window: &mut Window,
    cx: &mut Context<AppShell>,
    compact: bool,
    active: bool,
    unread: bool,
    shell: &gpui::WeakEntity<AppShell>,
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
    let keyboard_shell = shell.clone();
    let click_shell = shell.clone();
    let label = if unread {
        "Hull conversation, unread response"
    } else {
        "Hull conversation"
    };
    let mut row = HullRow::new(id)
        .selected(active)
        .track_focus(&focus)
        .focusable()
        .relative()
        .items_center()
        .gap(px(crate::theme::SIDEBAR_STATUS_GAP))
        .text_size(px(BODY_SIZE))
        .accessibility_label(label)
        .on_click(move |_, window, cx| {
            let _ = click_shell.update(cx, |shell, cx| shell.open_hull_conversation(window, cx));
        });
    row = if compact {
        row.size(px(crate::theme::SIDEBAR_RAIL_BUTTON))
            .justify_center()
            .tooltip(label)
    } else {
        row.w_full()
            .h(px(PROJECT_LIST_ROW_HEIGHT))
            .px(px(crate::theme::SIDEBAR_ROW_PAD_X))
    };
    row = row.child(
        div()
            .w(px(crate::theme::SIDEBAR_STATUS_SLOT))
            .flex()
            .justify_center()
            .child(
                Icon::new(gpui_kit::assets::IconName::MessageCircle)
                    .size(px(if compact {
                        ICON_SIZE
                    } else {
                        crate::theme::SIDEBAR_NAV_ICON_SIZE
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
                let _ = keyboard_shell.update(cx, |shell, cx| {
                    shell.open_hull_conversation(window, cx);
                });
                window.prevent_default();
                cx.stop_propagation();
            }
        })
        .child(row)
        .into_any_element()
}
