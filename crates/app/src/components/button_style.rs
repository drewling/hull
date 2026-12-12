use gpui::{Hsla, Styled, transparent_black};
use gpui_component::{ActiveTheme as _, button::Button};

use crate::composer_pill::control_glass;

/// The fill a solid pill button draws.
#[derive(Clone, Copy)]
pub(crate) enum SolidTone {
    Primary,
    Outline,
    Danger,
}

/// A pill button with an opaque fill and border. Native glass samples the window backdrop, not the
/// painted page: in the real window it reads black in both themes and swallows the accent and the
/// label, so tones that carry text or an accent stay solid.
pub(crate) fn solid(button: Button, tone: SolidTone) -> Button {
    button
        .bg(transparent_black())
        .border_0()
        .underlay(SolidFill(tone))
}

/// A pill button drawn over native glass tinted with `tint`. The one glass implementation is
/// `control_glass::underlay`, shared with the composer, toasts and menus.
pub(crate) fn native_glass(button: Button, id: impl Into<String>, tint: Hsla) -> Button {
    button
        .bg(transparent_black())
        .border_0()
        // The radius is clamped to half the shorter side: every glass button is a pill or circle.
        .underlay(control_glass::underlay(id.into(), 1000., tint, 1.))
}

#[derive(gpui::IntoElement)]
struct SolidFill(SolidTone);

impl gpui::RenderOnce for SolidFill {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let theme = cx.theme();
        let (fill, edge) = match self.0 {
            SolidTone::Primary => (theme.primary, theme.primary),
            SolidTone::Outline => (theme.input_background(), theme.border),
            SolidTone::Danger => (theme.danger, theme.danger),
        };
        gpui::div()
            .absolute()
            .inset_0()
            .rounded(gpui::px(1000.))
            .border_1()
            .border_color(edge)
            .bg(fill)
    }
}
