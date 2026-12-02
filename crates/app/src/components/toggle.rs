use gpui::{App, ElementId, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit::{
    assets::IconName,
    base::{Checkbox, CheckboxState, Switch, spring},
};

use crate::theme::ActiveHullTheme as _;

const TRACK_WIDTH: f32 = 36.0;
const TRACK_HEIGHT: f32 = 20.0;
const THUMB_SIZE: f32 = 16.0;
const CHECKBOX_MARK_SIZE: f32 = 18.0;

pub(crate) fn checkbox(
    id: impl Into<ElementId>,
    state: CheckboxState,
    disabled: bool,
    cx: &App,
) -> Checkbox {
    let theme = cx.hull_theme();
    let marked = state != CheckboxState::Unchecked;
    Checkbox::new(id)
        .state(state)
        .disabled(disabled)
        .size(px(crate::theme::CONTROL_HEIGHT_SM))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .border_2()
        .border_color(gpui::transparent_black())
        .when(!disabled, |checkbox| {
            checkbox
                .hover(move |style| style.bg(theme.hover))
                .active(move |style| style.bg(theme.selected))
                .focus_visible(move |style| style.border_color(theme.focus))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(CHECKBOX_MARK_SIZE))
                .rounded(px(crate::theme::spacing::XXS))
                .border_1()
                .border_color(if marked && !disabled {
                    theme.accent
                } else {
                    theme.border_strong
                })
                .bg(if disabled {
                    theme.disabled_surface
                } else if marked {
                    theme.accent
                } else {
                    theme.bg
                })
                .flex()
                .items_center()
                .justify_center()
                .when(marked, |indicator| {
                    indicator.child(
                        Icon::new(if state == CheckboxState::Indeterminate {
                            IconName::Minus
                        } else {
                            IconName::Check
                        })
                        .size(px(crate::theme::INLINE_ICON_SIZE))
                        .text_color(if disabled {
                            theme.text_muted
                        } else {
                            theme.on_accent
                        }),
                    )
                }),
        )
}

pub(crate) fn toggle(id: impl Into<ElementId>, checked: bool, disabled: bool, cx: &App) -> Switch {
    let id = id.into();
    let theme = cx.hull_theme();
    let track = if checked {
        cx.theme().tokens.primary
    } else if theme.increase_contrast {
        cx.theme().tokens.switch
    } else {
        gpui_component::theme::ThemeToken::from(gpui::Hsla::from(theme.border))
    };
    let track_edge = |color: gpui::Rgba| {
        gpui::BoxShadow::new(px(0.), px(0.), color.into())
            .spread_radius(px(1.))
            .inset()
    };
    let rest_edge = || {
        (!checked)
            .then(|| track_edge(theme.border_strong))
            .into_iter()
            .collect()
    };
    Switch::new(id.clone())
        .group("hull-toggle")
        .checked(checked)
        .disabled(disabled)
        .w(px(TRACK_WIDTH))
        .h(px(TRACK_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(TRACK_HEIGHT / 2.0))
        .border_1()
        .p(px(1.0))
        .border_color(gpui::transparent_black())
        .bg(track)
        .shadow(rest_edge())
        .when(!disabled, |switch| {
            // The border paints over inset shadows, so keyboard focus wins over hover.
            switch
                .hover(|style| style.shadow(vec![track_edge(theme.text_muted)]))
                .active(|style| style.bg(track.opacity(0.8)).shadow(rest_edge()))
        })
        .when(disabled, |switch| switch.cursor_not_allowed().opacity(0.45))
        .focus_visible(move |style| {
            style
                .border_2()
                .p_0()
                .border_color(theme.focus)
                .shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(0.), theme.surface.into())
                        .spread_radius(px(3.))
                        .inset(),
                ])
        })
        .child(Thumb {
            id,
            checked,
            disabled,
        })
}

#[derive(IntoElement)]
struct Thumb {
    id: ElementId,
    checked: bool,
    disabled: bool,
}

impl RenderOnce for Thumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let x = spring(
            (self.id.clone(), "thumb"),
            px(if self.checked {
                TRACK_WIDTH - TRACK_HEIGHT
            } else if self.disabled {
                0.
            } else {
                1.
            }),
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        );
        div()
            .id((self.id, "thumb-face"))
            .relative()
            .left(x)
            .size(px(THUMB_SIZE))
            .rounded_full()
            .bg(cx.hull_theme().raised)
            .when(!self.disabled, |thumb| {
                thumb.group_active("hull-toggle", |style| style.opacity(0.8))
            })
    }
}
