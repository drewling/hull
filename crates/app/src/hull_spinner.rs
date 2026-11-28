//! Shared animated box loader for labeled in-flight work states.

use std::sync::OnceLock;
use std::time::Instant;

use crate::theme::ActiveHullTheme as _;
use gpui::{AnyElement, Hsla, IntoElement, Styled, canvas, px};

use crate::hull_spinner_motion::{MOVER_OPACITY, REDUCED_MOTION_OPACITY, mover_at, trail_at};
use crate::interaction_motion::{LOADER_ORBIT, LOADER_TRAIL};

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Spinner footprints for inline and hero waiting states.
pub(crate) const HULL_SPINNER_INLINE_SIZE: f32 = 16.0;
pub(crate) const HULL_SPINNER_HERO_SIZE: f32 = 48.0;

pub(crate) fn hull_spinner(size: f32, muted: bool, cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
    let ink = if muted && !theme.increase_contrast {
        theme.text_muted
    } else {
        theme.text
    };
    hull_spinner_inked(size, ink, theme.text, cx)
}

pub(crate) fn hull_spinner_inked(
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
    let theme = cx.hull_theme();
    let high_contrast = theme.increase_contrast;
    let ink: Hsla = ink.into();
    let static_ink: Hsla = static_ink.into();
    let cell_size = cell_size_for_footprint(size);

    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let static_opacity = if high_contrast {
                Some(1.0)
            } else if cx.reduce_motion() {
                Some(REDUCED_MOTION_OPACITY)
            } else {
                None
            };
            if let Some(opacity) = static_opacity {
                crate::hull_spinner_grid::paint(
                    bounds,
                    crate::hull_spinner_grid::LoaderFrame {
                        trail: [opacity; 4],
                        mover: None,
                    },
                    crate::hull_spinner_grid::LoaderStyle {
                        cell_size,
                        mover_opacity: 1.0,
                        color: static_ink,
                    },
                    window,
                );
                return;
            }

            window.request_animation_frame();
            let elapsed = EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32();
            crate::hull_spinner_grid::paint(
                bounds,
                crate::hull_spinner_grid::LoaderFrame {
                    trail: trail_at((elapsed / LOADER_TRAIL.as_secs_f32()).fract()),
                    mover: Some(mover_at((elapsed / LOADER_ORBIT.as_secs_f32()).fract())),
                },
                crate::hull_spinner_grid::LoaderStyle {
                    cell_size,
                    mover_opacity: MOVER_OPACITY,
                    color: ink,
                },
                window,
            );
        },
    )
    .size(px(size))
    .into_any_element()
}

fn cell_size_for_footprint(size: f32) -> f32 {
    (size / (2.0 * std::f32::consts::SQRT_2) * 2.0).floor() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window, px, size};

    struct SpinnerHost;

    impl Render for SpinnerHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            hull_spinner(HULL_SPINNER_INLINE_SIZE, true, cx)
        }
    }

    #[gpui::test]
    fn reduced_motion_spinner_does_not_schedule_animation(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(100.0), px(100.0)), |_, _| SpinnerHost);
        cx.run_until_parked();

        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0
        );
    }

    #[gpui::test]
    fn increased_contrast_spinner_does_not_schedule_animation(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            crate::theme::Theme::set_active(gpui::WindowAppearance::Light, true, cx);
        });
        let window = cx.open_window(size(px(100.0), px(100.0)), |_, _| SpinnerHost);
        cx.run_until_parked();

        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0
        );
    }
}
