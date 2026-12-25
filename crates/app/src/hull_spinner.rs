//! Shared loader for labeled in-flight work states: the Hull symbol in motion.

use std::sync::OnceLock;
use std::time::Duration;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    AnyElement, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, TransformationMatrix,
    Window, canvas, point, px,
};

pub(crate) use crate::hull_spinner_motion::LoaderMode;
use crate::hull_spinner_motion::{FRAME, Outline, Pose, outlines, resting};

const REDUCED_MOTION_OPACITY: f32 = 0.6;
/// Draws the symbol 5% larger, to match the icons beside it, in the same footprint. The frame's
/// spare room absorbs it: only the top of a hop passes the edge, by under a tenth of a pixel.
const DRAWN_SCALE: f32 = 1.05;
/// The loader moves at 60 frames a second, on faster displays too.
pub(crate) const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// Atlas keys for the resting bowl and block, in that order.
const PARTS: [&str; 2] = ["hull-loader-bowl", "hull-loader-block"];

/// Spinner footprints for inline and hero waiting states.
pub(crate) const HULL_SPINNER_INLINE_SIZE: f32 = crate::theme::ICON_SIZE;
pub(crate) const HULL_SPINNER_HERO_SIZE: f32 = 48.0;

pub(crate) fn hull_spinner(size: f32, muted: bool, cx: &gpui::App) -> AnyElement {
    hull_spinner_for(LoaderMode::Working, size, muted, cx)
}

pub(crate) fn hull_spinner_for(
    mode: LoaderMode,
    size: f32,
    muted: bool,
    cx: &gpui::App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let ink = if muted && !theme.increase_contrast {
        theme.text_muted
    } else {
        theme.text
    };
    hull_spinner_inked(mode, size, ink, theme.text, cx)
}

pub(crate) fn hull_spinner_inked(
    mode: LoaderMode,
    size: f32,
    ink: gpui::Rgba,
    static_ink: gpui::Rgba,
    cx: &gpui::App,
) -> AnyElement {
    let size = if size <= 0.0 {
        HULL_SPINNER_INLINE_SIZE
    } else {
        size
    };
    let high_contrast = cx.hull_theme().increase_contrast;

    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let bounds = bounds.dilate(bounds.size.width * ((DRAWN_SCALE - 1.0) / 2.0));
            let color = if high_contrast {
                static_ink.into()
            } else if cx.reduce_motion() {
                Hsla::from(static_ink).opacity(REDUCED_MOTION_OPACITY)
            } else {
                paint_moving(mode, bounds, ink.into(), window, cx);
                return;
            };
            for outline in outlines(Pose::default()) {
                paint_outline(bounds, &outline, color, window);
            }
        },
    )
    .size(px(size))
    .into_any_element()
}

/// Paints the resting shapes once; the window then moves them before each frame, so a
/// working spinner redraws nothing else.
fn paint_moving(
    mode: LoaderMode,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
    cx: &gpui::App,
) {
    static SHAPES: OnceLock<[String; 2]> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| resting().map(|outline| svg(&outline)));
    let device = window.scale_factor();
    let origin = (
        f32::from(bounds.origin.x) * device,
        f32::from(bounds.origin.y) * device,
    );
    let scale = f32::from(bounds.size.width) * device / FRAME;
    for (part, (path, shape)) in PARTS.into_iter().zip(shapes).enumerate() {
        let motion = move |elapsed: Duration| {
            let pose = mode.pose_at(elapsed.div_duration_f32(mode.cycle()));
            let placement = pose.placements()[part];
            let [[a, b], [c, d]] = placement.linear;
            // `placement` is in frame units; the sprite is moved in device pixels.
            TransformationMatrix {
                rotation_scale: placement.linear,
                translation: [
                    origin.0 + scale * placement.shift.0 - (a * origin.0 + b * origin.1),
                    origin.1 + scale * placement.shift.1 - (c * origin.0 + d * origin.1),
                ],
            }
        };
        if let Err(error) = window.paint_sampled_svg(
            bounds,
            path.into(),
            shape.as_bytes(),
            color,
            FRAME_INTERVAL,
            motion,
            cx,
        ) {
            tracing::warn!(%error, "could not paint the loader");
        }
    }
}

fn svg(outline: &Outline) -> String {
    let at = |(x, y): (f32, f32)| format!("{x} {y}");
    let curves: String = outline
        .curves
        .iter()
        .map(|&(a, b, end)| format!("C{} {} {}", at(a), at(b), at(end)))
        .collect();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{FRAME}\" height=\"{FRAME}\"><path d=\"M{}{curves}Z\"/></svg>",
        at(outline.start)
    )
}

fn paint_outline(bounds: Bounds<Pixels>, outline: &Outline, color: Hsla, window: &mut Window) {
    let scale = bounds.size.width / FRAME;
    let place = |(x, y)| bounds.origin + point(scale * x, scale * y);
    let mut path = PathBuilder::fill();
    path.move_to(place(outline.start));
    for (control_a, control_b, end) in outline.curves {
        path.cubic_bezier_to(place(end), place(control_a), place(control_b));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
