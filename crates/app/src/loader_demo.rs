//! Scratch-only exploration of the preferred Loader 2 CSS reference.
//!
//! Start with `hull --demo-loader-2 --data-dir <existing-scratch-directory>`.
//! This standalone view deliberately bypasses `AppShell` and Runtime Store setup.

use std::time::Instant;

use gpui::{
    Bounds, Context, Hsla, IntoElement, PathBuilder, Render, Window, canvas, div, point,
    prelude::*, px, rgb,
};

const CANVAS_SIZE: f32 = 196.0;
const CELL: f32 = 33.0;
const ROTATION: f32 = std::f32::consts::FRAC_PI_4;
const TWO_SECONDS: f32 = 2.0;
const FOUR_SECONDS: f32 = 4.0;

pub struct LoaderDemo {
    started_at: Instant,
}

impl LoaderDemo {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
        }
    }
}

impl Render for LoaderDemo {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.started_at.elapsed().as_secs_f32();
        window.request_animation_frame();

        let background = if matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ) {
            rgb(0x0010_1114)
        } else {
            rgb(0x00f4_f4f5)
        };
        let ink = rgb(0x00ff_ffff);
        let trail_phase = elapsed.rem_euclid(FOUR_SECONDS) / FOUR_SECONDS;
        let mover_phase = elapsed.rem_euclid(TWO_SECONDS) / TWO_SECONDS;

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(background)
            .font_family(".AppleSystemUIFont")
            .child(
                div()
                    .w(px(420.0))
                    .h(px(348.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .rounded(px(20.0))
                    .bg(rgb(0x0017_191e))
                    .text_color(ink)
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(0x00a9_adb7))
                            .child("HULL MOTION STUDY  /  02"),
                    )
                    .child(
                        canvas(
                            move |_, _, _| (trail_phase, mover_phase),
                            move |bounds: Bounds<gpui::Pixels>, (trail, mover), window, _| {
                                paint_loader(bounds, trail, mover, window, ink.into());
                            },
                        )
                        .size(px(CANVAS_SIZE)),
                    )
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Loader 2"),
                    )
                    .child(
                        div()
                            .mt(px(8.0))
                            .text_size(px(12.0))
                            .text_color(rgb(0x00a9_adb7))
                            .child("2 s orbit · 4 s light trail · live GPUI frames"),
                    ),
            )
    }
}

fn paint_loader(
    bounds: Bounds<gpui::Pixels>,
    trail_phase: f32,
    mover_phase: f32,
    window: &mut Window,
    color: Hsla,
) {
    let origin_x = bounds.center().x;
    let origin_y = bounds.center().y;
    // Loader 2's four shadow tiles illuminate clockwise around the moving tile.
    let trail_positions = [(0.0, 0.0), (CELL, 0.0), (CELL, CELL), (0.0, CELL)];
    let trail_t = trail_phase * 8.0;
    for ((x, y), offset) in trail_positions.into_iter().zip([0.0_f32, 1.0, 2.0, 3.0]) {
        let segment = (trail_t - offset).rem_euclid(8.0);
        let alpha = (1.0 - (segment - 0.5).abs() / 1.25).clamp(0.0, 1.0) * 0.84;
        if alpha > 0.01 {
            let mut shade = color;
            shade.a *= alpha;
            paint_diamond(
                window,
                origin_x,
                origin_y,
                Diamond {
                    left: x - CELL,
                    top: y - CELL,
                    width: CELL,
                    height: CELL,
                    flip_scale: 1.0,
                },
                shade,
            );
        }
    }

    // The small tile follows the 2x2 perimeter and narrows as its CSS 3D flip
    // crosses each edge. GPUI's 2D painter renders this as a readable projection.
    let eased = cubic_ease(mover_phase);
    let corner = eased * 4.0;
    let corners = [
        (0.0, 0.0),
        (CELL, 0.0),
        (CELL, CELL),
        (0.0, CELL),
        (0.0, 0.0),
    ];
    let (from, to, edge_t) = if corner < 1.0 {
        (corners[0], corners[1], corner)
    } else if corner < 2.0 {
        (corners[1], corners[2], corner - 1.0)
    } else if corner < 3.0 {
        (corners[2], corners[3], corner - 2.0)
    } else {
        (corners[3], corners[4], corner - 3.0)
    };
    let (from_x, from_y) = from;
    let (to_x, to_y) = to;
    let x = from_x + (to_x - from_x) * edge_t;
    let y = from_y + (to_y - from_y) * edge_t;
    let flip_scale = (std::f32::consts::PI * edge_t).cos().abs().max(0.08);
    paint_diamond(
        window,
        origin_x,
        origin_y,
        Diamond {
            left: x - CELL,
            top: y - CELL,
            width: CELL,
            height: CELL,
            flip_scale,
        },
        color,
    );
}

#[derive(Clone, Copy)]
struct Diamond {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    flip_scale: f32,
}

fn paint_diamond(
    window: &mut Window,
    origin_x: gpui::Pixels,
    origin_y: gpui::Pixels,
    diamond: Diamond,
    color: Hsla,
) {
    let center_x = diamond.left + diamond.width * 0.5;
    let center_y = diamond.top + diamond.height * 0.5;
    let half_width = diamond.width * 0.5;
    let half_height = diamond.height * 0.5 * diamond.flip_scale;
    let points = [
        rotate_point(center_x, center_y - half_height, origin_x, origin_y),
        rotate_point(center_x + half_width, center_y, origin_x, origin_y),
        rotate_point(center_x, center_y + half_height, origin_x, origin_y),
        rotate_point(center_x - half_width, center_y, origin_x, origin_y),
    ];
    let mut path = PathBuilder::fill();
    path.move_to(points[0]);
    for point in points.into_iter().skip(1) {
        path.line_to(point);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn rotate_point(
    x: f32,
    y: f32,
    origin_x: gpui::Pixels,
    origin_y: gpui::Pixels,
) -> gpui::Point<gpui::Pixels> {
    let dx = x;
    let dy = y;
    point(
        origin_x + px(dx * ROTATION.cos() - dy * ROTATION.sin()),
        origin_y + px(dx * ROTATION.sin() + dy * ROTATION.cos()),
    )
}

fn cubic_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}
