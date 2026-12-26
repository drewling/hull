use gpui::{
    Hsla, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled,
    transparent_black,
};
use gpui_component::{ActiveTheme as _, button::Button};

use crate::composer_pill::control_glass;
use crate::theme::ActiveHullTheme as _;

/// The fill a solid pill button draws.
#[derive(Clone, Copy)]
pub(crate) enum SolidTone {
    Primary,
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
        .underlay(control_glass::underlay(id.into(), 1000., tint, false))
}

/// The resting material of a standalone action: glass tinted with the raised surface, inside the
/// button's own border, which is the only outline. The button keeps its own fill, which shows instead while it is disabled or
/// fading, under Reduce transparency or Increase contrast, and when the caller sets a fill.
pub(crate) fn glass(button: Button) -> Button {
    button.underlay(GlassFill)
}

#[derive(gpui::IntoElement)]
struct GlassFill;

impl gpui::RenderOnce for GlassFill {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let text = cx.hull_theme().text;
        let tint = cx.hull_theme().raised;
        let pill = || gpui::div().absolute().inset_0().rounded(gpui::px(1000.));
        pill()
            .child(control_glass::underlay(
                "button-glass".into(),
                1000.,
                tint.into(),
                true,
            ))
            // Glass does not react to the pointer, so the tint does.
            .child(
                pill()
                    .id("glass-feedback")
                    .group_hover("button-underlay", |style| style.bg(text.opacity(0.06)))
                    .group_active("button-underlay", |style| style.bg(text.opacity(0.12))),
            )
    }
}

#[derive(gpui::IntoElement)]
struct SolidFill(SolidTone);

impl gpui::RenderOnce for SolidFill {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let theme = cx.theme();
        let (fill, edge) = match self.0 {
            SolidTone::Primary => (theme.primary, theme.primary),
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

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, ParentElement as _, Render, Styled as _, div, prelude::*};

    use crate::components::{ActionSize, ActionVariant, action_button};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
            let button = |id: &'static str| {
                action_button(id, ActionVariant::Default, ActionSize::Default)
                    .label("Stop")
                    .underlay(div().debug_selector(move || id.into()))
            };
            div()
                .child(button("resting"))
                .child(button("filled").bg(gpui::red()))
        }
    }

    /// The glass cutout would erase a fill that says something, such as Stop's. Offscreen tests
    /// draw no glass, so nothing else would notice.
    #[gpui::test]
    fn a_callers_fill_replaces_the_underlay(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|_, _| Host);
        assert!(window.debug_bounds("resting").is_some());
        assert!(window.debug_bounds("filled").is_none());
    }
}
