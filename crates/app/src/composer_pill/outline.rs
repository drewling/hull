//! The composer card's gradient outline, fill and glow, drawn as absolutely positioned layers behind
//! its content. gpui gradients have two stops, so the outline is two layers; the glow is gpui drop shadows.

use gpui::{
    Background, Div, Rgba, Styled as _, div, linear_color_stop, linear_gradient, px, relative, rgb,
};

use super::ComposerGlow;
use crate::theme::{COMPOSER_RADIUS, Theme};

/// FigCraft color/composer-gradient-blue, -pink, -amber; the doc uses the same values in light and dark.
const COMPOSER_GRADIENT: [u32; 3] = [0x0036_51d4, 0x00d4_36c4, 0x00d4_8a36];
/// Where the pink stop sits along the outline gradient (FigCraft stop 0.4239).
const COMPOSER_GRADIENT_PINK_STOP: f32 = 0.4239;
/// CSS angle that reproduces the FigCraft handle line (top right to bottom left of the 720x122 card)
/// in gpui's aspect-corrected gradient convention.
const COMPOSER_GRADIENT_ANGLE: f32 = 226.95;
const COMPOSER_GLOW: (f32, f32) = (40.0, 0.12);
const COMPOSER_GLOW_FOCUSED: (f32, f32) = (100.0, 0.30);
/// The opacity of the glow under the Hull chat card's glass, the same in every state.
#[cfg(any(target_os = "macos", windows))]
const GLOW_UNDER_GLASS: f32 = 0.30;

/// The glow is drawn as drop shadows and reproduces the design's progressive layer blur (sharp at the card
/// top, the full radius at the bottom): the card is cut into horizontal slices, each slice casts a shadow
/// whose Gaussian sigma grows with its height, and the shadows add up like a variable blur. Slice count,
/// sigma, offset and gain were fitted by least squares to the FigCraft export beside the card (light
/// theme); four slices fit as well as eight. Fractions of the design blur radius (100): sigma of a slice at
/// relative height `t` is `GLOW_SIGMA_PER_RADIUS * t` (gpui's blur radius is the Gaussian sigma), the
/// shift down, and the shadow opacity per unit of glow opacity.
const GLOW_ROWS: u32 = 4;
const GLOW_SIGMA_PER_RADIUS: f32 = 0.4707;
const GLOW_OFFSET_PER_RADIUS: f32 = 0.1057;
const GLOW_GAIN: f32 = 1.224;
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

/// A pink-clamped blue to pink layer under an amber layer that fades in from the pink stop makes
/// the three-stop gradient.
fn three_stops(color: impl Fn(Rgba) -> Rgba) -> [Background; 2] {
    let [blue, pink, amber] = COMPOSER_GRADIENT.map(|stop| color(rgb(stop)));
    let stop = COMPOSER_GRADIENT_PINK_STOP;
    [
        linear_gradient(
            COMPOSER_GRADIENT_ANGLE,
            linear_color_stop(blue, 0.0),
            linear_color_stop(pink, stop),
        ),
        linear_gradient(
            COMPOSER_GRADIENT_ANGLE,
            linear_color_stop(amber.alpha(0.0), stop),
            linear_color_stop(amber, 1.0),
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

/// How much the card glows: strong while the Hull chat composer has focus, soft at rest, none elsewhere.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GlowLevel {
    None,
    Soft,
    Strong,
}

impl GlowLevel {
    pub(super) fn of(glow: ComposerGlow, focused: bool) -> Self {
        match (glow, focused) {
            (ComposerGlow::Plain, _) => Self::None,
            (ComposerGlow::Hull, true) => Self::Strong,
            (ComposerGlow::Hull, false) => Self::Soft,
        }
    }

    /// Blur radius and opacity of the glow.
    fn strength(self) -> (f32, f32) {
        match self {
            Self::None => (0.0, 0.0),
            Self::Soft => COMPOSER_GLOW,
            Self::Strong => COMPOSER_GLOW_FOCUSED,
        }
    }
}

/// The animated glow blur, glow opacity and keyboard-ring opacity: each eases to the level's value so a
/// focus change fades the glow and the ring instead of switching them.
pub(super) fn motion(
    (glow, focused, keyboard_ring): (ComposerGlow, bool, bool),
    id: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ((f32, f32), f32) {
    use gpui_component::ActiveTheme as _;
    let spring_control = cx.theme().motion_tokens().spring_control;
    let (blur, alpha) = GlowLevel::of(glow, focused).strength();
    let channel = |name: &'static str| {
        gpui::ElementId::from((gpui::ElementId::Name(format!("{id}.glow").into()), name))
    };
    let blur = gpui_kit::base::spring(channel("blur"), blur, spring_control, window, cx);
    let alpha = gpui_kit::base::spring(channel("alpha"), alpha, spring_control, window, cx);
    let ring = gpui_kit::base::spring(
        channel("ring"),
        if keyboard_ring_visible(glow, keyboard_ring) {
            1.0_f32
        } else {
            0.0
        },
        spring_control,
        window,
        cx,
    );
    ((blur, alpha), ring)
}

/// Seat and lead composers draw a 2px outline for keyboard focus only; the Hull chat
/// has no ring because its glow carries focus, and a click gives no ring.
pub(super) fn keyboard_ring_visible(glow: ComposerGlow, keyboard_focus: bool) -> bool {
    glow == ComposerGlow::Plain && keyboard_focus
}

/// Layers in paint order. The Hull chat composer gets the glow (largest first) and the 1px gradient
/// outline. An unfocused plain composer gets a neutral outline, then the card fill.
pub(super) fn outline_layers(
    glow: ComposerGlow,
    ((blur, alpha), ring): ((f32, f32), f32),
    theme: Theme,
    glass_id: String,
) -> Vec<Div> {
    let Theme {
        border,
        accent,
        raised: fill,
        ..
    } = theme;
    let slices = (0..GLOW_ROWS).flat_map(|row| (0..GLOW_COLUMNS).map(move |column| (row, column)));
    let mut layers: Vec<Div> = slices
        .filter(|_| alpha > 0.001)
        .map(|(row, column)| {
            let height = (row as f32 + 0.5) / GLOW_ROWS as f32;
            let color = Rgba {
                a: alpha * GLOW_GAIN,
                ..column_color(column)
            };
            div()
                .absolute()
                .top(relative(row as f32 / GLOW_ROWS as f32))
                .h(relative(1.0 / GLOW_ROWS as f32))
                .left(relative(column as f32 / GLOW_COLUMNS as f32))
                .w(relative(1.0 / GLOW_COLUMNS as f32))
                .shadow(vec![
                    gpui::BoxShadow::new(
                        gpui::Pixels::ZERO,
                        px(blur * GLOW_OFFSET_PER_RADIUS),
                        color.into(),
                    )
                    .blur_radius(px(blur * GLOW_SIGMA_PER_RADIUS * height)),
                ])
        })
        .collect();
    if glow == ComposerGlow::Plain {
        // The neutral edge fades out as the focus ring fades in over it.
        layers.push(edge(Rgba {
            a: border.a * (1.0 - ring),
            ..border
        }));
        if ring > 0.001 {
            layers.push(
                edge(gpui::transparent_black())
                    .border_2()
                    .border_color(Rgba {
                        a: accent.a * ring,
                        ..accent
                    }),
            );
        }
    } else {
        layers.extend(three_stops(|color| color).map(edge));
    }
    #[cfg(target_os = "macos")]
    if glow == ComposerGlow::Hull {
        layers.push(gpui::ParentElement::child(
            div().absolute().top_0().left_0().right_0().bottom_0(),
            super::control_glass::glow(
                format!("{glass_id}.glow"),
                COMPOSER_RADIUS - 1.0,
                COMPOSER_GRADIENT.map(rgb),
                COMPOSER_GRADIENT_PINK_STOP,
                GLOW_UNDER_GLASS,
            ),
        ));
    }
    let panel = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .rounded(px(COMPOSER_RADIUS - 1.0));
    let panel = gpui::ParentElement::child(
        panel,
        super::control_glass::underlay(glass_id, COMPOSER_RADIUS - 1.0, fill.into(), 1.),
    );
    #[cfg(windows)]
    let panel = if glow == ComposerGlow::Hull && theme.dark {
        // Composite the under-glass colors over the Windows surface tint.
        let stops = three_stops(|color| fill.blend(color.alpha(GLOW_UNDER_GLASS)));
        gpui::ParentElement::children(
            panel,
            stops.map(|background| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(COMPOSER_RADIUS - 1.0))
                    .bg(background)
            }),
        )
    } else {
        panel
    };
    layers.push(panel);
    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keyboard_focus_on_a_seat_or_lead_composer_draws_the_ring() {
        assert!(keyboard_ring_visible(ComposerGlow::Plain, true));
        assert!(
            !keyboard_ring_visible(ComposerGlow::Plain, false),
            "a click or rest is not keyboard focus"
        );
        assert!(
            !keyboard_ring_visible(ComposerGlow::Hull, true),
            "the Hull chat has no ring"
        );
    }
}
