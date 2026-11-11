//! Shared rotated tile grid for the animated box loader.

use gpui::{Bounds, Hsla, PathBuilder, Window, point, px};

use crate::hull_spinner_motion::{CELL_SIZE, Mover};

const ROTATION: f32 = std::f32::consts::FRAC_PI_4;

#[derive(Clone, Copy)]
pub(super) struct LoaderFrame {
    pub trail: [f32; 4],
    pub mover: Option<Mover>,
}

#[derive(Clone, Copy)]
pub(super) struct LoaderStyle {
    pub cell_size: f32,
    pub mover_opacity: f32,
    pub color: Hsla,
}

pub(super) fn paint(
    bounds: Bounds<gpui::Pixels>,
    frame: LoaderFrame,
    style: LoaderStyle,
    window: &mut Window,
) {
    let scale = style.cell_size / CELL_SIZE;
    let origin = bounds.center();
    let trail_positions = [
        (0.0, 0.0),
        (CELL_SIZE, 0.0),
        (CELL_SIZE, CELL_SIZE),
        (0.0, CELL_SIZE),
    ];

    for ((x, y), alpha) in trail_positions.into_iter().zip(frame.trail) {
        if alpha > 0.01 {
            let mut shade = style.color;
            shade.a *= alpha;
            paint_square(
                window,
                origin,
                &Square {
                    left: (x - CELL_SIZE) * scale,
                    top: (y - CELL_SIZE) * scale,
                    size: style.cell_size,
                    flip_scale_x: 1.0,
                    flip_scale_y: 1.0,
                },
                shade,
            );
        }
    }

    if let Some(mover) = frame.mover {
        let mut mover_color = style.color;
        mover_color.a *= style.mover_opacity;
        paint_square(
            window,
            origin,
            &Square {
                left: (mover.x - CELL_SIZE) * scale,
                top: (mover.y - CELL_SIZE) * scale,
                size: style.cell_size,
                flip_scale_x: mover.flip_scale_x,
                flip_scale_y: mover.flip_scale_y,
            },
            mover_color,
        );
    }
}

struct Square {
    left: f32,
    top: f32,
    size: f32,
    flip_scale_x: f32,
    flip_scale_y: f32,
}

fn paint_square(
    window: &mut Window,
    origin: gpui::Point<gpui::Pixels>,
    square: &Square,
    color: Hsla,
) {
    let center_x = square.left + square.size * 0.5;
    let center_y = square.top + square.size * 0.5;
    let points = [
        (square.left, square.top),
        (square.left + square.size, square.top),
        (square.left + square.size, square.top + square.size),
        (square.left, square.top + square.size),
    ]
    .map(|(x, y)| {
        let x = center_x + (x - center_x) * square.flip_scale_x;
        let y = center_y + (y - center_y) * square.flip_scale_y;
        let rotated_x = x * ROTATION.cos() - y * ROTATION.sin();
        let rotated_y = x * ROTATION.sin() + y * ROTATION.cos();
        point(origin.x + px(rotated_x), origin.y + px(rotated_y))
    });

    let mut path = PathBuilder::fill();
    if let Some((first, rest)) = points.split_first() {
        path.move_to(*first);
        for point in rest {
            path.line_to(*point);
        }
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
