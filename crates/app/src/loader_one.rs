//! Loader 1 CSS timing and its two independently folding halves.

use gpui::{Bounds, Hsla, PathBuilder, Window, point, px};

const PERIOD_SECONDS: f32 = 1.0;
const ROOT_TRANSLATE: [(f32, f32); 6] = [
    (0.0, 0.0),
    (0.25, 0.0),
    (0.49, -0.75),
    (0.50, -0.75),
    (0.75, -1.50),
    (1.0, -1.50),
];
const ROOT_SCALE_Y: [(f32, f32); 6] = [
    (0.0, 1.0),
    (0.25, 1.0),
    (0.49, 1.0),
    (0.50, -1.0),
    (0.75, -1.0),
    (1.0, -1.0),
];
const HALF_ROTATION: [(f32, f32); 3] = [
    (0.25, 0.0),
    (0.50, std::f32::consts::FRAC_PI_2),
    (0.75, 0.0),
];
const DISPLAY_SCALE: f32 = 3.4375;
const ROOT_WIDTH: f32 = 19.2 * DISPLAY_SCALE;
const ROOT_HEIGHT: f32 = ROOT_WIDTH;
const HALF_WIDTH: f32 = ROOT_WIDTH * 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    translate_y_fraction: f32,
    scale_y: f32,
    before_rotation: f32,
    after_rotation: f32,
}

pub(super) fn frame_at(elapsed_seconds: f32) -> Frame {
    let phase = elapsed_seconds.rem_euclid(PERIOD_SECONDS) / PERIOD_SECONDS;
    let fold = sample(&HALF_ROTATION, phase);
    Frame {
        translate_y_fraction: sample(&ROOT_TRANSLATE, phase),
        scale_y: sample(&ROOT_SCALE_Y, phase),
        before_rotation: -fold,
        after_rotation: fold,
    }
}

pub(super) fn paint(bounds: Bounds<gpui::Pixels>, frame: Frame, window: &mut Window, color: Hsla) {
    let root_left = bounds.center().x - px(ROOT_WIDTH * 0.5);
    let root_top = bounds.center().y - px(ROOT_HEIGHT * 0.5);
    let root_origin_y = ROOT_HEIGHT * 1.25;
    let root_translation_y = frame.translate_y_fraction * ROOT_HEIGHT;

    paint_half(
        window,
        root_left,
        root_top,
        (0.0, 0.0),
        frame.before_rotation,
        root_origin_y,
        frame.scale_y,
        root_translation_y,
        color,
    );
    paint_half(
        window,
        root_left,
        root_top,
        (HALF_WIDTH, 0.0),
        frame.after_rotation,
        root_origin_y,
        frame.scale_y,
        root_translation_y,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_half(
    window: &mut Window,
    root_left: gpui::Pixels,
    root_top: gpui::Pixels,
    top_left: (f32, f32),
    rotation: f32,
    root_origin_y: f32,
    root_scale_y: f32,
    root_translation_y: f32,
    color: Hsla,
) {
    // Both halves hinge around the shared midpoint at the bottom edge.
    let hinge = (HALF_WIDTH, ROOT_HEIGHT);
    let corners = [
        top_left,
        (top_left.0 + HALF_WIDTH, 0.0),
        (top_left.0 + HALF_WIDTH, ROOT_HEIGHT),
        (top_left.0, ROOT_HEIGHT),
    ];
    let points = corners.map(|(x, y)| {
        let (x, y) = rotate_about((x, y), hinge, rotation);
        let y = root_origin_y + (y - root_origin_y) * root_scale_y + root_translation_y;
        point(root_left + px(x), root_top + px(y))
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

fn rotate_about(point: (f32, f32), origin: (f32, f32), angle: f32) -> (f32, f32) {
    let dx = point.0 - origin.0;
    let dy = point.1 - origin.1;
    (
        origin.0 + dx * angle.cos() - dy * angle.sin(),
        origin.1 + dx * angle.sin() + dy * angle.cos(),
    )
}

fn sample(keyframes: &[(f32, f32)], phase: f32) -> f32 {
    if phase <= keyframes[0].0 {
        return keyframes[0].1;
    }
    for pair in keyframes.windows(2) {
        let (start_phase, start_value) = pair[0];
        let (end_phase, end_value) = pair[1];
        if phase <= end_phase {
            let progress = (phase - start_phase) / (end_phase - start_phase);
            return start_value + (end_value - start_value) * progress;
        }
    }
    keyframes[keyframes.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::{ROOT_HEIGHT, frame_at};

    fn near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.001);
    }

    #[test]
    fn loader_one_holds_then_folds_and_flips_on_css_keyframes() {
        let rest = frame_at(0.0);
        near(rest.translate_y_fraction, 0.0);
        near(rest.scale_y, 1.0);
        near(rest.before_rotation, 0.0);
        near(rest.after_rotation, 0.0);

        let open_wings = frame_at(0.4);
        near(open_wings.translate_y_fraction, -0.46875);
        near(open_wings.before_rotation, -std::f32::consts::PI * 0.3);
        near(open_wings.after_rotation, std::f32::consts::PI * 0.3);

        let midpoint = frame_at(0.5);
        near(midpoint.translate_y_fraction, -0.75);
        near(midpoint.scale_y, -1.0);
        near(midpoint.before_rotation, -std::f32::consts::FRAC_PI_2);
        near(midpoint.after_rotation, std::f32::consts::FRAC_PI_2);

        let wrapped_shape = frame_at(0.75);
        near(wrapped_shape.translate_y_fraction, -1.5);
        near(wrapped_shape.scale_y, -1.0);
        near(
            wrapped_shape.translate_y_fraction * ROOT_HEIGHT,
            -ROOT_HEIGHT * 1.5,
        );
    }
}
