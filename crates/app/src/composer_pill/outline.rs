//! The composer card's gradient outline, fill and glow, drawn as absolutely positioned layers behind
//! its content. gpui gradients have two stops and there is no layer blur, so both are built from layers.

use gpui::{Background, Div, Rgba, Styled as _, div, linear_color_stop, linear_gradient, px, rgb};

use super::ComposerGlow;
use crate::theme::{
    COMPOSER_GLOW, COMPOSER_GLOW_WELCOME, COMPOSER_GRADIENT, COMPOSER_GRADIENT_ANGLE,
    COMPOSER_GRADIENT_PINK_STOP, COMPOSER_RADIUS,
};

/// Rectangles in the glow stack; more steps make a smoother falloff at a small paint cost.
const GLOW_STEPS: u32 = 16;
/// Measured against the FigCraft export: the stack ran 1.7x to 3.7x too strong beside the card at gain 1.
const GLOW_GAIN: f32 = 0.45;

/// A pink-clamped blue to pink layer under an amber layer that fades in from the pink stop makes the
/// three-stop gradient; `fade` scales every stop's opacity.
fn three_stops(fade: impl Fn(Rgba) -> Rgba) -> [Background; 2] {
    let [blue, pink, amber] = COMPOSER_GRADIENT.map(rgb);
    let stop = COMPOSER_GRADIENT_PINK_STOP;
    [
        linear_gradient(
            COMPOSER_GRADIENT_ANGLE,
            linear_color_stop(fade(blue), 0.0),
            linear_color_stop(fade(pink), stop),
        ),
        linear_gradient(
            COMPOSER_GRADIENT_ANGLE,
            linear_color_stop(fade(Rgba { a: 0.0, ..amber }), stop),
            linear_color_stop(fade(amber), 1.0),
        ),
    ]
}

/// A 1px layer around the card: absolute, one pixel outside its padding box.
fn edge(background: impl Into<gpui::Fill>) -> Div {
    div()
        .absolute()
        .top(px(-1.))
        .left(px(-1.))
        .right(px(-1.))
        .bottom(px(-1.))
        .rounded(px(COMPOSER_RADIUS))
        .bg(background)
}

/// Layers in paint order. The Hull chat composer gets the glow (largest first) and the 1px gradient
/// outline; every other composer gets a plain 1px `border` outline. Then the card fill.
pub(super) fn outline_layers(glow: ComposerGlow, border: Rgba, fill: Rgba) -> Vec<Div> {
    let (blur, alpha) = match glow {
        ComposerGlow::HullWelcome => COMPOSER_GLOW_WELCOME,
        ComposerGlow::Hull => COMPOSER_GLOW,
        ComposerGlow::Plain => (0.0, 0.0),
    };
    let steps = GLOW_STEPS as f32;
    let mut layers: Vec<Div> = (1..=GLOW_STEPS)
        .filter(|_| glow != ComposerGlow::Plain)
        .flat_map(|step| {
            // Each rectangle reaches further (most below, least above, like the design's blur that is
            // sharp at the top and full radius at the bottom) and is fainter, so the falloff is smooth.
            let reach = blur * step as f32 / steps;
            let layer_alpha =
                alpha * GLOW_GAIN * 2.0 * (steps - step as f32 + 1.0) / (steps * (steps + 1.0));
            three_stops(move |color| Rgba {
                a: color.a * layer_alpha,
                ..color
            })
            .map(|background| {
                div()
                    .absolute()
                    .top(px(-reach * 0.15))
                    .left(px(-reach * 0.6))
                    .right(px(-reach * 0.6))
                    .bottom(px(-reach))
                    .rounded(px(COMPOSER_RADIUS + reach))
                    .bg(background)
            })
        })
        .collect();
    if glow == ComposerGlow::Plain {
        layers.push(edge(border));
    } else {
        layers.extend(three_stops(|color| color).map(edge));
    }
    layers.push(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .rounded(px(COMPOSER_RADIUS - 1.0))
            .bg(fill),
    );
    layers
}
