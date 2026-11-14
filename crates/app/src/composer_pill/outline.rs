//! The composer card's gradient outline, fill and glow, drawn as absolutely positioned layers behind
//! its content. gpui gradients have two stops, so the outline is two layers; the glow is gpui drop shadows.

use gpui::{
    Background, Div, Rgba, Styled as _, div, linear_color_stop, linear_gradient, px, relative, rgb,
};

use super::ComposerGlow;
use crate::theme::{
    COMPOSER_GLOW, COMPOSER_GLOW_WELCOME, COMPOSER_GRADIENT, COMPOSER_GRADIENT_ANGLE,
    COMPOSER_GRADIENT_PINK_STOP, COMPOSER_RADIUS,
};

/// The glow is drawn as drop shadows. The design's progressive layer blur (100px at 30% opacity) was fitted
/// by least squares to the FigCraft export (strips beside the card, light theme) and one Gaussian shadow,
/// shifted down and shrunk, matched it to about 3/765 RGB deficit (RMS) beside the card in both themes.
/// These are that fit as fractions of the design blur radius: gpui's blur radius is the Gaussian sigma,
/// then offset down, spread, and peak opacity per unit of glow opacity.
const GLOW_BLUR_PER_RADIUS: f32 = 0.3645;
const GLOW_OFFSET_PER_RADIUS: f32 = 0.322;
const GLOW_SPREAD_PER_RADIUS: f32 = -0.141;
const GLOW_PEAK_PER_OPACITY: f32 = 1.533;
/// A shadow has one colour, so the glow is a row of equal shadows, each in the gradient colour at its
/// centre; the blur blends neighbours into a smooth horizontal gradient.
const GLOW_COLUMNS: u32 = 5;

/// The outline gradient's colour at the middle of a column of a 720px composer: blue at the top right
/// to amber at the bottom left, so the horizontal position maps to `0.5 - (f - 0.5) * 0.864`.
fn column_color(column: u32) -> Rgba {
    let [blue, pink, amber] = COMPOSER_GRADIENT.map(rgb);
    let centre = (column as f32 + 0.5) / GLOW_COLUMNS as f32;
    let at = 0.5 - (centre - 0.5) * 0.864;
    let (from, to, mix) = if at < COMPOSER_GRADIENT_PINK_STOP {
        (blue, pink, at / COMPOSER_GRADIENT_PINK_STOP)
    } else {
        (
            pink,
            amber,
            (at - COMPOSER_GRADIENT_PINK_STOP) / (1.0 - COMPOSER_GRADIENT_PINK_STOP),
        )
    };
    let blend = |from: f32, to: f32| from + (to - from) * mix;
    Rgba {
        r: blend(from.r, to.r),
        g: blend(from.g, to.g),
        b: blend(from.b, to.b),
        a: 1.0,
    }
}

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
    let mut layers: Vec<Div> = (0..GLOW_COLUMNS)
        .filter(|_| glow != ComposerGlow::Plain)
        .map(|column| {
            let color = Rgba {
                a: alpha * GLOW_PEAK_PER_OPACITY,
                ..column_color(column)
            };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(column as f32 / GLOW_COLUMNS as f32))
                .w(relative(1.0 / GLOW_COLUMNS as f32))
                .rounded(px(COMPOSER_RADIUS))
                .shadow(vec![
                    gpui::BoxShadow::new(
                        gpui::Pixels::ZERO,
                        px(blur * GLOW_OFFSET_PER_RADIUS),
                        color.into(),
                    )
                    .blur_radius(px(blur * GLOW_BLUR_PER_RADIUS))
                    .spread_radius(px(blur * GLOW_SPREAD_PER_RADIUS)),
                ])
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
