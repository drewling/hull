use super::*;
use crate::theme::{
    COMPOSER_GLOW, COMPOSER_GLOW_WELCOME, COMPOSER_GRADIENT, COMPOSER_GRADIENT_ANGLE,
    COMPOSER_GRADIENT_PINK_STOP, COMPOSER_RADIUS, composer_focus_ring,
};
use gpui::AnyElement;
use gpui_component::input::Textarea;
use gpui_kit::TestSupportExt;

/// Rectangles in the glow stack; more steps make a smoother falloff at a small paint cost.
const GLOW_STEPS: u32 = 16;
/// Measured against the FigCraft export: the stack ran 1.7x to 3.7x too strong beside the card at gain 1.
const GLOW_GAIN: f32 = 0.45;

impl Composer {
    pub(super) fn open_folder_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.status.show_open_folder {
            return None;
        }
        let theme = cx.hull_theme();
        let button = gpui_kit::base::Button::new("hull-open-folder")
            .accessibility_label("Open folder")
            .track_focus(&self.focus.open_folder)
            .tab_stop(true)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenFolder)))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .hover(|style| style.bg(theme.hover))
            .active(|style| style.bg(theme.selected))
            .focus_visible(|style| style.border_2().border_color(theme.focus))
            .child("Open folder");
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::XS))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .id("hull-no-project-hint")
                        .aria_label("Add a project folder so Hull has somewhere to work.")
                        .child("Add a project folder so Hull has somewhere to work.")
                        .test_support(),
                )
                .child(button)
                .when_some(self.status.open_folder_error.clone(), |row, error| {
                    row.child(div().text_color(theme.status_error).child(error))
                })
                .into_any_element(),
        )
    }

    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        voice_busy: bool,
        focused: bool,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let [blue, pink, amber] = COMPOSER_GRADIENT.map(gpui::rgb);
        let amber_clear = gpui::Rgba { a: 0.0, ..amber };
        // gpui gradients have two stops, so the three-stop outline is a pink-clamped blue to pink
        // layer under an amber layer that fades in from the pink stop.
        let outline = |background: gpui::Background| {
            div()
                .absolute()
                .top(px(-1.))
                .left(px(-1.))
                .right(px(-1.))
                .bottom(px(-1.))
                .rounded(px(COMPOSER_RADIUS))
                .bg(background)
        };
        let stop = COMPOSER_GRADIENT_PINK_STOP;
        let (glow_blur, glow_alpha) = if self.status.welcome {
            COMPOSER_GLOW_WELCOME
        } else {
            COMPOSER_GLOW
        };
        // gpui has no layer blur, so the progressive glow is a stack of the same gradient outline
        // rectangles. Each grows a little further (most below, least above, as the design's blur
        // grows from sharp at the top to full radius at the bottom) and fades with distance.
        let glow_layers = (1..=GLOW_STEPS).flat_map(|step| {
            let reach = glow_blur * step as f32 / GLOW_STEPS as f32;
            // Outer rectangles are fainter, so the falloff is smooth instead of banded.
            let steps = GLOW_STEPS as f32;
            let layer_alpha = glow_alpha * GLOW_GAIN * 2.0 * (steps - step as f32 + 1.0)
                / (steps * (steps + 1.0));
            let fade = |color: gpui::Rgba| gpui::Rgba {
                a: color.a * layer_alpha,
                ..color
            };
            let frame = move |background: gpui::Background| {
                div()
                    .absolute()
                    .top(px(-reach * 0.15))
                    .left(px(-reach * 0.6))
                    .right(px(-reach * 0.6))
                    .bottom(px(-reach))
                    .rounded(px(COMPOSER_RADIUS + reach))
                    .bg(background)
            };
            [
                frame(gpui::linear_gradient(
                    COMPOSER_GRADIENT_ANGLE,
                    gpui::linear_color_stop(fade(blue), 0.0),
                    gpui::linear_color_stop(fade(pink), stop),
                )),
                frame(gpui::linear_gradient(
                    COMPOSER_GRADIENT_ANGLE,
                    gpui::linear_color_stop(fade(amber_clear), stop),
                    gpui::linear_color_stop(fade(amber), 1.0),
                )),
            ]
        });
        div()
            .id(format!("{}.surface", self.config.id_prefix))
            .relative()
            .w_full()
            .max_w(px(self.config.max_width))
            .flex()
            .flex_col()
            .gap(px(if self.config.reserve_model_status_line {
                spacing::SM
            } else {
                spacing::XS
            }))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(focused, |card| {
                card.shadow(composer_focus_ring(theme.focus, theme.bg))
            })
            .when(!focused, gpui::Styled::shadow_md)
            .text_color(theme.text)
            .children(glow_layers)
            .child(outline(gpui::linear_gradient(
                COMPOSER_GRADIENT_ANGLE,
                gpui::linear_color_stop(blue, 0.0),
                gpui::linear_color_stop(pink, stop),
            )))
            .child(outline(gpui::linear_gradient(
                COMPOSER_GRADIENT_ANGLE,
                gpui::linear_color_stop(amber_clear, stop),
                gpui::linear_color_stop(amber, 1.0),
            )))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .rounded(px(COMPOSER_RADIUS - 1.0))
                    .bg(theme.raised),
            )
            .child(
                Textarea::new(&self.editor)
                    .appearance(false)
                    .bordered(false)
                    .disabled(self.status.editor_disabled || voice_busy)
                    .bg(gpui::transparent_black())
                    .h(editor_height)
                    .w_full()
                    .text_size(px(self.config.input_size))
                    .text_color(theme.text)
                    .accessibility_id(format!("{}.input", self.config.id_prefix))
                    .aria_label(self.status.input_label.clone()),
            )
    }

    pub(super) fn container(
        &self,
        recovery_notice: Option<AnyElement>,
        open_folder: Option<AnyElement>,
        pill: impl IntoElement,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(format!("{}.composer", self.config.id_prefix))
            .w_full()
            .max_w(px(self.config.max_width))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .when_some(recovery_notice, gpui::ParentElement::child)
            .when_some(open_folder, gpui::ParentElement::child)
            .child(pill)
    }
}
