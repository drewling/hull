//! Shapes and choreography for the Hull loader: the symbol's bowl somersaults off its block,
//! lands with a squash and rocks to a stop. Alternate hops turn the other way.

use std::f32::consts::{PI, TAU};

/// Frame in symbol units. The resting symbol is centred in it, so beside text it stands on the
/// baseline at about cap height; the space above is just enough for the hop.
pub(super) const FRAME: f32 = 93.0;
const BOWL_WIDTH: f32 = 35.427;
const BOWL_HEIGHT: f32 = 26.296;
/// Depth below the rim where the bowl's round underside begins; it turns about this line.
const BOWL_SHOULDER: f32 = 10.582;
const BLOCK_TOP: f32 = 33.235;
const BLOCK_HEIGHT: f32 = 26.296;
const CORNER: f32 = 2.53;
/// Cubic handle length for a quarter circle of radius 1.
const KAPPA: f32 = 0.5523;

// Fractions of one hop.
const CROUCH_END: f32 = 0.12;
const LAND: f32 = 0.42;
const HOP_HEIGHT: f32 = 6.0;
const HOP_SQUASH: f32 = 0.16;
const LANDING_SQUASH: f32 = 0.2;
const ROCK_ANGLE: f32 = 0.38;
const ROCK_SWINGS: f32 = 2.0;

pub(super) type Point = (f32, f32);

/// A closed outline: a start point, then cubic segments as (control, control, end).
pub(super) struct Outline {
    pub start: Point,
    pub curves: [(Point, Point, Point); 8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Pose {
    lift: f32,
    angle: f32,
    /// Sideways travel as the round underside rolls on the block.
    roll: f32,
    squash: f32,
}

/// The pose at `hops` cycles since the loader started; every whole number is the resting symbol.
pub(super) fn pose_at(hops: f32) -> Pose {
    let phase = hops.fract();
    let direction = if hops as u64 % 2 == 0 { 1.0 } else { -1.0 };
    if phase < CROUCH_END {
        return Pose {
            squash: HOP_SQUASH * (phase / CROUCH_END * PI * 0.5).sin(),
            ..Pose::default()
        };
    }
    if phase < LAND {
        let air = (phase - CROUCH_END) / (LAND - CROUCH_END);
        return Pose {
            lift: HOP_HEIGHT * 4.0 * air * (1.0 - air),
            angle: direction * TAU * air * air * (3.0 - 2.0 * air),
            // Springs out of the crouch into a brief stretch, then flattens for landing.
            squash: HOP_SQUASH * (1.0 - 5.0 * air).max(-0.25) * (1.0 - air),
            ..Pose::default()
        };
    }
    let rest = (phase - LAND) / (1.0 - LAND);
    let fade = (1.0 - rest).powi(2);
    let rock = direction * ROCK_ANGLE * fade * (rest * ROCK_SWINGS * TAU).sin();
    Pose {
        angle: rock,
        roll: rock * (BOWL_HEIGHT - BOWL_SHOULDER),
        squash: LANDING_SQUASH * fade.powi(2) * (rest * 5.0 * PI).sin(),
        ..Pose::default()
    }
}

/// The bowl and block outlines, inside a `FRAME` square with its origin at the top left.
pub(super) fn outlines(pose: Pose) -> [Outline; 2] {
    let left = (FRAME - BOWL_WIDTH) * 0.5;
    let floor = BLOCK_TOP + BLOCK_HEIGHT;
    let headroom = (FRAME - floor) * 0.5;
    let center = BOWL_WIDTH * 0.5;
    let (sin, cos) = pose.angle.sin_cos();
    // Squashing keeps each shape's area, and everything above the floor sinks with it.
    let height = 1.0 - pose.squash;
    let place = move |(x, y): Point| {
        (
            left + center + (x - center) / height,
            headroom + floor + (y - floor) * height,
        )
    };
    let bowl = rounded(0.0, BOWL_HEIGHT, center, BOWL_HEIGHT - BOWL_SHOULDER).map(|(x, y)| {
        let (x, y) = (x - center, y - BOWL_SHOULDER);
        place((
            center + pose.roll + x * cos - y * sin,
            BOWL_SHOULDER - pose.lift + x * sin + y * cos,
        ))
    });
    let block = rounded(BLOCK_TOP, BLOCK_HEIGHT, CORNER, CORNER).map(place);
    [bowl, block]
}

impl Outline {
    fn map(self, place: impl Fn(Point) -> Point) -> Self {
        Self {
            start: place(self.start),
            curves: self
                .curves
                .map(|(a, b, end)| (place(a), place(b), place(end))),
        }
    }
}

/// A symbol-wide shape with small top corners and elliptical bottom corners.
fn rounded(top: f32, height: f32, radius_x: f32, radius_y: f32) -> Outline {
    let (right, bottom) = (BOWL_WIDTH, top + height);
    let handle = CORNER * (1.0 - KAPPA);
    let (handle_x, handle_y) = (radius_x * (1.0 - KAPPA), radius_y * (1.0 - KAPPA));
    let line = |from: Point, to: Point| (from, to, to);
    Outline {
        start: (CORNER, top),
        curves: [
            line((CORNER, top), (right - CORNER, top)),
            (
                (right - handle, top),
                (right, top + handle),
                (right, top + CORNER),
            ),
            line((right, top + CORNER), (right, bottom - radius_y)),
            (
                (right, bottom - handle_y),
                (right - handle_x, bottom),
                (right - radius_x, bottom),
            ),
            line((right - radius_x, bottom), (radius_x, bottom)),
            (
                (handle_x, bottom),
                (0.0, bottom - handle_y),
                (0.0, bottom - radius_y),
            ),
            line((0.0, bottom - radius_y), (0.0, top + CORNER)),
            ((0.0, top + handle), (handle, top), (CORNER, top)),
        ],
    }
}

#[cfg(test)]
mod tests;
