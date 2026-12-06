use gpui::{
    Hsla, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled,
    div, px, transparent_black,
};
use gpui_component::{ActiveTheme as _, button::Button};

use crate::composer_pill::control_glass;

const POINTER_GROUP: &str = "hull-pointer-border";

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
        // The radius is clamped to half the shorter side: every glass button is a pill or circle.
        control_glass::underlay("button-glass".into(), 1000., tint, 1.)
    }
}

pub(crate) trait ButtonStyle: Sized {
    /// Draw native glass beneath the button instead of a fill and border.
    fn glass(self, tint: GlassTint) -> Self;
    /// Draw the hover and pressed border as a ring over the button's own corners.
    /// Call after the corner radius is set.
    fn pointer_border(self, hover: impl Into<Hsla>, pressed: impl Into<Hsla>) -> Self;
}

impl ButtonStyle for Button {
    fn glass(self, tint: GlassTint) -> Self {
        self.bg(transparent_black())
            .border_0()
            .child(GlassLayer(tint))
    }

    fn pointer_border(mut self, hover: impl Into<Hsla>, pressed: impl Into<Hsla>) -> Self {
        let (hover, pressed) = (hover.into(), pressed.into());
        let radii = self.style().corner_radii.clone();
        let mut ring = div()
            .id("pointer-border")
            .absolute()
            .inset_0()
            .border(px(1.))
            .border_color(transparent_black())
            .group_hover(POINTER_GROUP, move |style| style.border_color(hover))
            .group_active(POINTER_GROUP, move |style| style.border_color(pressed));
        ring.style().corner_radii = radii;
        self.group(POINTER_GROUP).child(ring)
    }
}
