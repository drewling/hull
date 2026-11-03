//! CSS-keyframe timing and projected 2D geometry for Loader 2.

pub(super) const CELL_SIZE: f32 = 24.0;
pub(super) const ORBIT_SECONDS: f32 = 2.0;
pub(super) const TRAIL_SECONDS: f32 = 4.0;
pub(super) const MOVER_OPACITY: f32 = 0.85;
pub(super) const REDUCED_MOTION_OPACITY: f32 = 0.6;
const PI: f32 = std::f32::consts::PI;

const TRAIL_KEYFRAMES: [(f32, [f32; 4]); 9] = [
    (0.00, [0.0, 0.0, 0.0, 0.0]),
    (0.12, [1.0, 0.0, 0.0, 0.0]),
    (0.25, [1.0, 1.0, 0.0, 0.0]),
    (0.37, [1.0, 1.0, 1.0, 0.0]),
    (0.50, [1.0, 1.0, 1.0, 1.0]),
    (0.62, [0.0, 1.0, 1.0, 1.0]),
    (0.75, [0.0, 0.0, 1.0, 1.0]),
    (0.87, [0.0, 0.0, 0.0, 1.0]),
    (1.00, [0.0, 0.0, 0.0, 0.0]),
];

const MOVER_KEYFRAMES: [(f32, f32, f32, f32, f32); 5] = [
    (0.00, 0.0, 0.0, 0.0, 0.0),
    (0.25, CELL_SIZE, 0.0, 0.0, PI),
    (0.50, CELL_SIZE, CELL_SIZE, -PI, PI),
    (0.75, 0.0, CELL_SIZE, -PI, 2.0 * PI),
    (1.00, 0.0, 0.0, 0.0, 2.0 * PI),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mover {
    pub x: f32,
    pub y: f32,
    pub flip_scale_x: f32,
    pub flip_scale_y: f32,
}

pub(super) fn trail_at(phase: f32) -> [f32; 4] {
    let phase = phase.clamp(0.0, 1.0);
    for pair in TRAIL_KEYFRAMES.windows(2) {
        let (start, start_alpha) = pair[0];
        let (end, end_alpha) = pair[1];
        if phase <= end {
            let local = css_ease((phase - start) / (end - start));
            return std::array::from_fn(|index| {
                start_alpha[index] + (end_alpha[index] - start_alpha[index]) * local
            });
        }
    }
    TRAIL_KEYFRAMES[0].1
}

pub(super) fn mover_at(phase: f32) -> Mover {
    let phase = phase.clamp(0.0, 1.0);
    for pair in MOVER_KEYFRAMES.windows(2) {
        let (start, from_x, from_y, from_rotate_x, from_rotate_y) = pair[0];
        let (end, to_x, to_y, to_rotate_x, to_rotate_y) = pair[1];
        if phase <= end {
            let edge = css_ease((phase - start) / (end - start));
            let rotate_x = lerp(from_rotate_x, to_rotate_x, edge);
            let rotate_y = lerp(from_rotate_y, to_rotate_y, edge);
            return Mover {
                x: lerp(from_x, to_x, edge),
                y: lerp(from_y, to_y, edge),
                flip_scale_x: rotate_y.cos(),
                flip_scale_y: rotate_x.cos(),
            };
        }
    }
    let (_, x, y, rotate_x, rotate_y) = MOVER_KEYFRAMES[0];
    Mover {
        x,
        y,
        flip_scale_x: rotate_y.cos(),
        flip_scale_y: rotate_x.cos(),
    }
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

// CSS `ease` is cubic-bezier(.25, .1, .25, 1). Solve x(t) by bounded search,
// then evaluate y(t), applying the easing independently to each keyframe edge.
fn css_ease(progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.0 {
        return 0.0;
    }
    if progress >= 1.0 {
        return 1.0;
    }
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..18 {
        let t = f32::midpoint(low, high);
        if bezier(t, 0.25, 0.25) < progress {
            low = t;
        } else {
            high = t;
        }
    }
    bezier(f32::midpoint(low, high), 0.1, 1.0)
}

fn bezier(t: f32, control_1: f32, control_2: f32) -> f32 {
    let inverse = 1.0 - t;
    3.0 * inverse * inverse * t * control_1 + 3.0 * inverse * t * t * control_2 + t * t * t
}

#[cfg(test)]
mod tests {
    use super::{CELL_SIZE, css_ease, mover_at, trail_at};

    #[test]
    fn trail_accumulates_four_opaque_tiles_at_half_cycle_then_clears() {
        assert_eq!(trail_at(0.0), [0.0; 4]);
        assert_eq!(trail_at(0.5), [1.0; 4]);
        assert_eq!(trail_at(1.0), [0.0; 4]);
        assert!(trail_at(0.06)[0] > 0.0 && trail_at(0.06)[0] < 1.0);
        assert_eq!(trail_at(0.06)[1..], [0.0; 3]);
    }

    #[test]
    fn mover_uses_css_edge_keyframes_and_alternates_flip_axes() {
        let right = mover_at(0.25);
        assert_eq!((right.x, right.y), (CELL_SIZE, 0.0));
        assert!((right.flip_scale_x + 1.0).abs() < 0.001);
        assert!((right.flip_scale_y - 1.0).abs() < 0.001);

        let bottom = mover_at(0.5);
        assert_eq!((bottom.x, bottom.y), (CELL_SIZE, CELL_SIZE));
        assert!((bottom.flip_scale_x + 1.0).abs() < 0.001);
        assert!((bottom.flip_scale_y + 1.0).abs() < 0.001);

        let left = mover_at(0.75);
        assert_eq!((left.x, left.y), (0.0, CELL_SIZE));
        assert!((left.flip_scale_x - 1.0).abs() < 0.001);
        assert!((left.flip_scale_y + 1.0).abs() < 0.001);

        let halfway_down_first_edge = mover_at(0.125);
        assert_eq!(halfway_down_first_edge.y, 0.0);
        assert!(halfway_down_first_edge.x > 0.0 && halfway_down_first_edge.x < CELL_SIZE);
        assert!(halfway_down_first_edge.flip_scale_x < 1.0);
    }

    #[test]
    fn css_easing_is_monotonic_and_preserves_endpoints() {
        assert_eq!(css_ease(0.0), 0.0);
        assert_eq!(css_ease(1.0), 1.0);
        assert!(css_ease(0.25) < css_ease(0.5));
        assert!(css_ease(0.5) < css_ease(0.75));
    }
}
