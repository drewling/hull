//! Scratch-only exploration of the preferred Loader 2 CSS reference.
//!
//! Start with `hull --demo-loader-2 --data-dir <existing-scratch-directory>`.
//! This standalone view deliberately bypasses `AppShell` and Runtime Store setup.

use std::time::Instant;

use crate::loader_motion::{mover_at, trail_at};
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
        let trail = trail_at(elapsed.rem_euclid(FOUR_SECONDS) / FOUR_SECONDS);
        let mover = mover_at(elapsed.rem_euclid(TWO_SECONDS) / TWO_SECONDS);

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
                            move |_, _, _| (trail, mover),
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
    trail: [f32; 4],
    mover: crate::loader_motion::Mover,
    window: &mut Window,
    color: Hsla,
) {
    let origin_x = bounds.center().x;
    let origin_y = bounds.center().y;
    // Loader 2's four shadow tiles illuminate clockwise around the moving tile.
    let trail_positions = [(0.0, 0.0), (CELL, 0.0), (CELL, CELL), (0.0, CELL)];
    for ((x, y), alpha) in trail_positions.into_iter().zip(trail) {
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
                    flip_scale_x: 1.0,
                    flip_scale_y: 1.0,
                },
                shade,
            );
        }
    }

    // The small tile follows the 2x2 perimeter and narrows as its CSS 3D flip
    // crosses each edge. GPUI's 2D painter renders this as a readable projection.
    paint_diamond(
        window,
        origin_x,
        origin_y,
        Diamond {
            left: mover.x - CELL,
            top: mover.y - CELL,
            width: CELL,
            height: CELL,
            flip_scale_x: mover.flip_scale_x,
            flip_scale_y: mover.flip_scale_y,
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
    flip_scale_x: f32,
    flip_scale_y: f32,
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
    let half_width = diamond.width * 0.5 * diamond.flip_scale_x;
    let half_height = diamond.height * 0.5 * diamond.flip_scale_y;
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
