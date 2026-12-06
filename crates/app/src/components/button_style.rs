use gpui::{IntoElement as _, Styled, transparent_black};
use gpui_component::{ActiveTheme as _, button::Button};

use crate::composer_pill::control_glass;

/// What a glass button is tinted with: the fill its solid look would have.
#[derive(Clone, Copy)]
pub(crate) enum GlassTint {
    Primary,
    Outline,
    Danger,
    Clear,
}

#[derive(gpui::IntoElement)]
struct GlassLayer(GlassTint);

impl gpui::RenderOnce for GlassLayer {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let theme = cx.theme();
        let tint = match self.0 {
            GlassTint::Primary => theme.primary,
            GlassTint::Outline => theme.input_background(),
            GlassTint::Danger => theme.danger,
            GlassTint::Clear => transparent_black(),
        };
        // Native glass here samples the window backdrop, not the painted page: in the real window it
        // reads black in both themes and swallows the accent and the label. Tones draw their solid
        // fill; only the clear selector keeps native glass.
        if !matches!(self.0, GlassTint::Clear) {
            let edge = if matches!(self.0, GlassTint::Outline) {
                theme.border
            } else {
                tint
            };
            return gpui::div()
                .absolute()
                .inset_0()
                .rounded(gpui::px(1000.))
                .border_1()
                .border_color(edge)
                .bg(tint)
                .into_any_element();
        }
        // The radius is clamped to half the shorter side: every glass button is a pill or circle.
        control_glass::underlay("button-glass".into(), 1000., tint, 1.).into_any_element()
    }
}

/// Draw native glass beneath the button instead of a fill and border.
pub(crate) fn glass(button: Button, tint: GlassTint) -> Button {
    button
        .bg(transparent_black())
        .border_0()
        .underlay(GlassLayer(tint))
}
