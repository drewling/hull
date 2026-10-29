//! Shared group rows for the project sidebar tree.

use super::{AppShell, Theme, sidebar_tree_state::SidebarTreeState};
use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
};

impl AppShell {
    fn set_sidebar_group(&mut self, key: String, open: bool, cx: &mut Context<Self>) {
        if let Err(error) = cx.global_mut::<SidebarTreeState>().set_open(key, open) {
            self.project_notice = Some(error);
        }
        cx.notify();
    }
}

pub(super) struct GroupRow<'a> {
    pub key: String,
    pub label: &'a str,
    pub count: Option<usize>,
    pub depth: u16,
    pub open: bool,
    pub focus: &'a FocusHandle,
    pub parent: &'a FocusHandle,
}

pub(super) fn render(
    group: GroupRow<'_>,
    theme: &Theme,
    shell: &WeakEntity<AppShell>,
) -> AnyElement {
    let click_shell = shell.clone();
    let keyboard_shell = shell.clone();
    let click_key = group.key.clone();
    let keyboard_key = group.key.clone();
    let open = group.open;
    let click_focus = group.focus.clone();
    let parent = group.parent.clone();
    let button = Button::new(group.key)
        .ghost()
        .tab_stop(false)
        .w_full()
        .h(px(crate::sidebar::ROW_HEIGHT))
        .rounded_none()
        .pl(px(crate::theme::SIDEBAR_TREE_LABEL_INSET
            + crate::theme::spacing::MD
                * f32::from(group.depth.saturating_sub(1))))
        .pr(px(crate::sidebar::ROW_PAD_X))
        .text_size(px(crate::theme::LABEL_SIZE))
        .text_color(theme.text_muted)
        .accessibility_label(format!(
            "{}, {}",
            group.label,
            if open { "expanded" } else { "collapsed" }
        ))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(crate::theme::spacing::XS))
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .small()
                    .text_color(theme.text_faint),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(group.label.to_owned()),
                )
                .when_some(group.count.filter(|count| *count > 0), |row, count| {
                    row.child(
                        div()
                            .text_size(px(crate::theme::META_SIZE))
                            .child(count.to_string()),
                    )
                }),
        )
        .on_click(move |_, window, cx| {
            click_focus.focus(window, cx);
            let _ = click_shell.update(cx, |shell, cx| {
                shell.set_sidebar_group(click_key.clone(), !open, cx)
            });
        });
    div()
        .w_full()
        .track_focus(group.focus)
        .tab_stop(true)
        .focus_visible(|style| style.shadow(vec![crate::hull_row::keyboard_focus_ring(theme)]))
        .on_key_down(move |event, window: &mut Window, cx| {
            if event.is_held {
                return;
            }
            let next = match event.keystroke.key.as_str() {
                "right" if !open => Some(true),
                "right" => {
                    window.focus_next(cx);
                    None
                }
                "left" if open => Some(false),
                "left" => {
                    parent.focus(window, cx);
                    None
                }
                "enter" | "return" | "space" => Some(!open),
                _ => return,
            };
            if let Some(next) = next {
                let _ = keyboard_shell.update(cx, |shell, cx| {
                    shell.set_sidebar_group(keyboard_key.clone(), next, cx)
                });
            }
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(button)
        .into_any_element()
}
