use gpui::{App, ElementId, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Icon};
use gpui_kit::{
    assets::IconName,
    base::{Checkbox, CheckboxState, Switch, spring},
};

use crate::theme::ActiveHullTheme as _;

/// Track width, track height and thumb size; a 2 px margin surrounds the thumb.
#[derive(Clone, Copy)]
struct ToggleSize(f32, f32, f32);

const TOGGLE: ToggleSize = ToggleSize(36.0, 20.0, 16.0);
/// For a sidebar row, where the full switch outweighs everything around it.
const COMPACT_TOGGLE: ToggleSize = ToggleSize(28.0, 16.0, 12.0);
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
    sized_toggle(id.into(), TOGGLE, checked, disabled, cx)
}

pub(crate) fn compact_toggle(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    cx: &App,
) -> Switch {
    sized_toggle(id.into(), COMPACT_TOGGLE, checked, disabled, cx)
}

fn sized_toggle(
    id: ElementId,
    size: ToggleSize,
    checked: bool,
    disabled: bool,
    cx: &App,
) -> Switch {
    let ToggleSize(width, height, _) = size;
    let theme = cx.hull_theme();
    let track = if checked {
        cx.theme().tokens.primary
    } else if theme.increase_contrast {
        cx.theme().tokens.switch
    } else {
        gpui_component::theme::ThemeToken::from(gpui::Hsla::from(theme.border_strong))
    };
    let track_edge = |color: gpui::Rgba| {
        gpui::BoxShadow::new(px(0.), px(0.), color.into())
            .spread_radius(px(1.))
            .inset()
    };
    Switch::new(id.clone())
        .group("hull-toggle")
        .checked(checked)
        .disabled(disabled)
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(height / 2.0))
        .border_1()
        .p(px(1.0))
        .border_color(gpui::transparent_black())
        .bg(track)
        .when(!disabled, |switch| {
            // The border paints over inset shadows, so keyboard focus wins over hover.
            switch
                .hover(|style| style.shadow(vec![track_edge(theme.border_strong)]))
                .active(|style| style.bg(track.opacity(0.8)))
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
            size,
            checked,
            disabled,
        })
}

#[derive(IntoElement)]
struct Thumb {
    id: ElementId,
    size: ToggleSize,
    checked: bool,
    disabled: bool,
}

impl RenderOnce for Thumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ToggleSize(width, height, thumb) = self.size;
        let x = spring(
            (self.id.clone(), "thumb"),
            px(if self.checked {
                width - height
            } else {
                0.
            }),
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        );
        div()
            .id((self.id, "thumb-face"))
            .relative()
            .left(x)
            .size(px(thumb))
            .rounded_full()
            .bg(cx.hull_theme().raised)
            .when(!self.disabled, |thumb| {
                thumb.group_active("hull-toggle", |style| style.opacity(0.8))
            })
    }
}
