//! Keyframe timing and projected geometry for the animated box loader.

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
        if let &[(start, start_alpha), (end, end_alpha)] = pair {
            if phase <= end {
                let local = css_ease((phase - start) / (end - start));
                let mut alpha = [0.0; 4];
                for ((result, from), to) in
                    alpha.iter_mut().zip(start_alpha.into_iter()).zip(end_alpha)
                {
                    *result = from + (to - from) * local;
                }
                return alpha;
            }
        }
    }
    [0.0; 4]
}

pub(super) fn mover_at(phase: f32) -> Mover {
    let phase = phase.clamp(0.0, 1.0);
    for pair in MOVER_KEYFRAMES.windows(2) {
        if let &[
            (start, from_x, from_y, from_rotate_x, from_rotate_y),
            (end, to_x, to_y, to_rotate_x, to_rotate_y),
        ] = pair
        {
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
    }
    Mover {
        x: 0.0,
        y: 0.0,
        flip_scale_x: 1.0,
        flip_scale_y: 1.0,
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn css_ease(progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    if progress <= 0.0 || progress >= 1.0 {
        return progress;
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
