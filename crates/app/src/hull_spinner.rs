//! Shared loader for labeled in-flight work states: the Hull symbol in motion.

use std::sync::OnceLock;
use std::time::Instant;

use crate::theme::ActiveHullTheme as _;
use gpui::{
    AnyElement, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, Window, canvas, point, px,
};

pub(crate) use crate::hull_spinner_motion::LoaderMode;
use crate::hull_spinner_motion::{FRAME, Outline, Pose, outlines};

const REDUCED_MOTION_OPACITY: f32 = 0.6;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Spinner footprints for inline and hero waiting states.
pub(crate) const HULL_SPINNER_INLINE_SIZE: f32 = 16.0;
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
            let (pose, color) = if high_contrast {
                (Pose::default(), static_ink.into())
            } else if cx.reduce_motion() {
                (
                    Pose::default(),
                    Hsla::from(static_ink).opacity(REDUCED_MOTION_OPACITY),
                )
            } else {
                window.request_animation_frame();
                let elapsed = EPOCH.get_or_init(Instant::now).elapsed();
                (
                    mode.pose_at(elapsed.div_duration_f32(mode.cycle())),
                    ink.into(),
                )
            };
            for outline in outlines(pose) {
                paint_outline(bounds, &outline, color, window);
            }
        },
    )
    .size(px(size))
    .into_any_element()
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
