//! Loader 2 for real, labeled in-flight work states.

use std::sync::OnceLock;
use std::time::Instant;

use gpui::{Hsla, IntoElement, Styled, canvas, px};

use crate::loader_motion::{
    MOVER_OPACITY, ORBIT_SECONDS, REDUCED_MOTION_OPACITY, TRAIL_SECONDS, mover_at, trail_at,
};
use crate::theme::{Theme, WAITING_MARK_INLINE_SIZE};

static EPOCH: OnceLock<Instant> = OnceLock::new();

pub(crate) fn waiting_mark(size: f32, theme: &Theme, muted: bool) -> impl IntoElement {
    let high_contrast = theme.increase_contrast;
    let ink: Hsla = if muted && !high_contrast {
        theme.text_muted.into()
    } else {
        theme.text.into()
    };
    let size = if size <= 0.0 {
        WAITING_MARK_INLINE_SIZE
    } else {
        size
    };
    // A two-cell square rotated 45 degrees has a 2√2-cell footprint.
    let cell_size = (size / (2.0 * std::f32::consts::SQRT_2) * 2.0).round() / 2.0;

    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let reduced_motion = cx.reduce_motion();
            if reduced_motion || high_contrast {
                let alpha = if high_contrast {
                    1.0
                } else {
                    REDUCED_MOTION_OPACITY
                };
                crate::loader_two::paint(bounds, [alpha; 4], None, cell_size, 1.0, window, ink);
                return;
            }

            window.request_animation_frame();
            let elapsed = EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32();
            crate::loader_two::paint(
                bounds,
                trail_at((elapsed / TRAIL_SECONDS).fract()),
                Some(mover_at((elapsed / ORBIT_SECONDS).fract())),
                cell_size,
                MOVER_OPACITY,
                window,
                ink,
            );
        },
    )
    .size(px(size))
}
