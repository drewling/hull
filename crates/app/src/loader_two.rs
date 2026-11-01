//! Loader 2's shared 45-degree tile grid and projected CSS flip.

use gpui::{Bounds, Hsla, PathBuilder, Window, point, px};

use crate::loader_motion::{CELL_SIZE, Mover};

const ROTATION: f32 = std::f32::consts::FRAC_PI_4;
pub(super) fn paint(
    bounds: Bounds<gpui::Pixels>,
    trail: [f32; 4],
    mover: Option<Mover>,
    cell_size: f32,
    mover_opacity: f32,
    window: &mut Window,
    color: Hsla,
) {
    let scale = cell_size / CELL_SIZE;
    let origin_x = bounds.center().x;
    let origin_y = bounds.center().y;
    let trail_positions = [
        (0.0, 0.0),
        (CELL_SIZE, 0.0),
        (CELL_SIZE, CELL_SIZE),
        (0.0, CELL_SIZE),
    ];

    for ((x, y), alpha) in trail_positions.into_iter().zip(trail) {
        if alpha > 0.01 {
            let mut shade = color;
            shade.a *= alpha;
            paint_square(
                window,
                origin_x,
                origin_y,
                (x - CELL_SIZE) * scale,
                (y - CELL_SIZE) * scale,
                cell_size,
                1.0,
                1.0,
                shade,
            );
        }
    }

    if let Some(mover) = mover {
        let mut mover_color = color;
        mover_color.a *= mover_opacity;
        paint_square(
            window,
            origin_x,
            origin_y,
            (mover.x - CELL_SIZE) * scale,
            (mover.y - CELL_SIZE) * scale,
            cell_size,
            mover.flip_scale_x,
            mover.flip_scale_y,
            mover_color,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_square(
    window: &mut Window,
    origin_x: gpui::Pixels,
    origin_y: gpui::Pixels,
    left: f32,
    top: f32,
    size: f32,
    flip_scale_x: f32,
    flip_scale_y: f32,
    color: Hsla,
) {
    let corners = square_corners(left, top, size, flip_scale_x, flip_scale_y);
    let points = corners.map(|(x, y)| {
        let rotated_x = x * ROTATION.cos() - y * ROTATION.sin();
        let rotated_y = x * ROTATION.sin() + y * ROTATION.cos();
        point(origin_x + px(rotated_x), origin_y + px(rotated_y))
    });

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

fn square_corners(
    left: f32,
    top: f32,
    size: f32,
    flip_scale_x: f32,
    flip_scale_y: f32,
) -> [(f32, f32); 4] {
    let center_x = left + size * 0.5;
    let center_y = top + size * 0.5;
    [
        (left, top),
        (left + size, top),
        (left + size, top + size),
        (left, top + size),
    ]
    .map(|(x, y)| {
        (
            center_x + (x - center_x) * flip_scale_x,
            center_y + (y - center_y) * flip_scale_y,
        )
    })
}

#[cfg(test)]
mod tests {
    
    






}
