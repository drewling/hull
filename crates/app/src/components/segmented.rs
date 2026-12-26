//! The two-way view switch: a pill that slides between two equal halves of a track.

use super::{ActionSize, ActionVariant, action_button};
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, spacing};
use gpui::{AnyElement, Context, KeyDownEvent, SharedString, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Disableable as _, FocusableExt as _};
use gpui_kit::base::spring;

/// The empty track, for a switch whose view cannot be shown yet.
pub(crate) fn segmented_track(cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let height = CONTROL_HEIGHT_SM + spacing::XXS * 2.;
    div()
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .gap(px(spacing::XXS))
        .rounded(px(height / 2.))
        .border_2()
        .border_color(theme.border)
        .bg(theme.surface)
}

/// Two segments, one selected. Each is a label for accessibility and what it shows; `select`
/// is called with the index chosen by click or arrow key.
pub(crate) fn segmented_control<V: 'static>(
    id: &'static str,
    segments: [(SharedString, AnyElement); 2],
    selected: usize,
    disabled: bool,
    select: fn(&mut V, usize, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let slide = spring(
        id,
        if selected == 1 { 1.0_f32 } else { 0.0 },
        cx.theme().motion_tokens().spring_control,
        window,
        cx,
    );
    let pill = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(gpui::relative(slide * 0.5))
        .w(gpui::relative(0.5))
        .child(
            div()
                .size_full()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(if theme.dark {
                    theme.selected
                } else {
                    theme.raised
                }),
        );
    let buttons = segments
        .into_iter()
        .enumerate()
        .map(|(index, (label, content))| {
            action_button((id, index), ActionVariant::Plain, ActionSize::Default)
                .accessibility_label(label)
                .child(content)
                .flex_1()
                .h(px(CONTROL_HEIGHT))
                .rounded(px(CONTROL_HEIGHT / 2.))
                .focus_ring(false)
                .focus_visible({
                    let ring = crate::theme::inset_focus_shadow(cx, px(spacing::XXXS));
                    move |style| style.shadow(vec![ring])
                })
                .text_color(if selected == index {
                    theme.text
                } else {
                    theme.text_muted
                })
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, window, cx| select(this, index, window, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if disabled || event.keystroke.modifiers != gpui::Modifiers::default() {
                        return;
                    }
                    // The two segment buttons are adjacent tab stops.
                    match (index, event.keystroke.key.as_str()) {
                        (0, "right") => {
                            select(this, 1, window, cx);
                            window.focus_next(cx);
                        }
                        (1, "left") => {
                            select(this, 0, window, cx);
                            window.focus_prev(cx);
                        }
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }))
                .tooltip("Switch tabs · ←/→")
        })
        .collect::<Vec<_>>();
    segmented_track(cx)
        .relative()
        .gap_0()
        .child(pill)
        .children(buttons)
}
