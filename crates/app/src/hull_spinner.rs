//! hull-spinner for real, labeled in-flight work states.

use std::sync::OnceLock;
use std::time::Instant;

use gpui::{Hsla, IntoElement, Styled, canvas, px};

use crate::hull_spinner_motion::{
    MOVER_OPACITY, ORBIT_SECONDS, REDUCED_MOTION_OPACITY, TRAIL_SECONDS, mover_at, trail_at,
};
use crate::theme::{HULL_SPINNER_INLINE_SIZE, Theme};

static EPOCH: OnceLock<Instant> = OnceLock::new();

pub(crate) fn hull_spinner(size: f32, theme: &Theme, muted: bool) -> impl IntoElement {
    let ink = if muted && !theme.increase_contrast {
        theme.text_muted
    } else {
        theme.text
    };
    hull_spinner_inked(size, theme, ink, theme.text)
}

/// The spinner in an explicit ink, for surfaces like the accent Send pill.
pub(crate) fn hull_spinner_inked(
    size: f32,
    theme: &Theme,
    ink: gpui::Rgba,
    static_ink: gpui::Rgba,
) -> impl IntoElement {
    let high_contrast = theme.increase_contrast;
    let ink: Hsla = ink.into();
    let static_ink: Hsla = static_ink.into();
    let size = if size <= 0.0 {
        HULL_SPINNER_INLINE_SIZE
    } else {
        size
    };
    let cell_size = cell_size_for_footprint(size);

    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let reduced_motion = cx.reduce_motion();
            #[cfg(feature = "offscreen-capture")]
            let reduced_motion = reduced_motion
                || cx
                    .try_global::<crate::transcript::capture::LoaderCapture>()
                    .is_some_and(|capture| capture.reduced_motion);
            if reduced_motion || high_contrast {
                let alpha = if high_contrast {
                    1.0
                } else {
                    REDUCED_MOTION_OPACITY
                };
                // Muted ink at 60% fell below 3:1 on the light surface. Preserve
                // the reduced-motion opacity with primary ink instead.
                crate::hull_spinner_grid::paint(
                    bounds, [alpha; 4], None, cell_size, 1.0, window, static_ink,
                );
                return;
            }

            window.request_animation_frame();
            let elapsed = EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32();
            crate::hull_spinner_grid::paint(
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

fn cell_size_for_footprint(size: f32) -> f32 {
    // The two-cell grid rotated 45 degrees spans 2√2 cells. Round down to a
    // half pixel so the diamond stays inside its fixed layout slot.
    (size / (2.0 * std::f32::consts::SQRT_2) * 2.0).floor() / 2.0
}

#[cfg(test)]
mod tests {
    use super::cell_size_for_footprint;

    #[test]
    fn scaled_diamond_fits_its_fixed_slot_at_inline_and_hero_sizes() {
        for slot in [16.0, 48.0] {
            let extent = cell_size_for_footprint(slot) * 2.0 * std::f32::consts::SQRT_2;
            assert!(extent <= slot);
            assert!(slot - extent < 2.0);
        }
    }
}
