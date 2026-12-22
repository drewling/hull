//! Shapes and choreography for the Hull loader: the symbol's bowl moves on its block, and how it
//! moves says what Hull is doing.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use crate::interaction_motion::{LOADER_HOP, LOADER_PRESS, LOADER_ROCK};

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

const THINKING_ANGLE: f32 = 0.34;

/// Fraction of a press by which the bowl has let go of the block.
const RELEASED: f32 = 0.78;
const PRESS_WINDUP: f32 = 5.0;
const PRESS_SQUASH: f32 = 0.28;
const RELEASE_STRETCH: f32 = 0.07;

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

/// What Hull is doing while it waits, shown by how the loader moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoaderMode {
    /// The model is reasoning: the bowl rocks slowly from side to side.
    Thinking,
    /// Tools are running or something is loading: the bowl somersaults off its block.
    Working,
    /// Context is compacting: the bowl presses the block flat.
    Compacting,
}

impl LoaderMode {
    pub(super) fn cycle(self) -> Duration {
        match self {
            Self::Thinking => LOADER_ROCK,
            Self::Working => LOADER_HOP,
            Self::Compacting => LOADER_PRESS,
        }
    }

    /// The pose `cycles` since the loader started; every whole number is the resting symbol.
    pub(super) fn pose_at(self, cycles: f32) -> Pose {
        let phase = cycles.fract();
        match self {
            Self::Thinking => rock(phase),
            Self::Working => hop(
                phase,
                if (cycles as u64).is_multiple_of(2) {
                    1.0
                } else {
                    -1.0
                },
            ),
            Self::Compacting => press(phase),
        }
    }
}

fn rock(phase: f32) -> Pose {
    // The third harmonic flattens the peaks, so the bowl lingers on each side.
    let turn = phase * TAU;
    Pose::rocked(THINKING_ANGLE * (turn.sin() + 0.18 * (3.0 * turn).sin()))
}

fn hop(phase: f32, direction: f32) -> Pose {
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
        squash: LANDING_SQUASH * fade.powi(2) * (rest * 5.0 * PI).sin(),
        ..Pose::rocked(rock)
    }
}

fn press(phase: f32) -> Pose {
    let raised = smoothstep(phase, 0.0, 0.22) - smoothstep(phase, 0.22, 0.38);
    let pressed = smoothstep(phase, 0.24, 0.42) - smoothstep(phase, 0.6, RELEASED);
    let rest = ((phase - RELEASED) / (1.0 - RELEASED)).max(0.0);
    Pose {
        lift: PRESS_WINDUP * raised - (BLOCK_TOP - BOWL_HEIGHT) * pressed,
        squash: PRESS_SQUASH * pressed - RELEASE_STRETCH * (rest * TAU).sin() * (1.0 - rest),
        ..Pose::default()
    }
}

fn smoothstep(phase: f32, from: f32, to: f32) -> f32 {
    let t = ((phase - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Pose {
    /// Where this pose moves the resting bowl and block.
    pub(super) fn placements(self) -> [Placement; 2] {
        let axis = FRAME * 0.5;
        let floor = HEADROOM + BLOCK_TOP + BLOCK_HEIGHT;
        let shoulder = HEADROOM + BOWL_SHOULDER;
        let (sin, cos) = self.angle.sin_cos();
        // Squashing keeps each shape's area, and everything above the floor sinks with it.
        let height = 1.0 - self.squash;
        let squash = Placement {
            linear: [[height.recip(), 0.0], [0.0, height]],
            shift: (axis - axis / height, floor - floor * height),
        };
        // The bowl turns about its shoulder, then rolls and lifts, before the squash.
        let turned = (
            axis + self.roll - (cos * axis - sin * shoulder),
            shoulder - self.lift - (sin * axis + cos * shoulder),
        );
        let bowl = Placement {
            linear: [[cos / height, -sin / height], [sin * height, cos * height]],
            shift: squash.apply(turned),
        };
        [bowl, squash]
    }

    /// The bowl tilted by `angle`, rolled along the block on its round underside.
    fn rocked(angle: f32) -> Self {
        Self {
            angle,
            roll: angle * (BOWL_HEIGHT - BOWL_SHOULDER),
            ..Self::default()
        }
    }
}

/// Where a pose puts a point of a resting outline: `linear` times the point, plus `shift`.
#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub linear: [[f32; 2]; 2],
    pub shift: Point,
}

impl Placement {
    fn apply(self, (x, y): Point) -> Point {
        let [[a, b], [c, d]] = self.linear;
        (a * x + b * y + self.shift.0, c * x + d * y + self.shift.1)
    }
}

const LEFT: f32 = (FRAME - BOWL_WIDTH) * 0.5;
const HEADROOM: f32 = (FRAME - BLOCK_TOP - BLOCK_HEIGHT) * 0.5;

/// The resting bowl and block, inside a `FRAME` square with its origin at the top left.
pub(super) fn resting() -> [Outline; 2] {
    let place = |(x, y): Point| (LEFT + x, HEADROOM + y);
    [
        rounded(
            0.0,
            BOWL_HEIGHT,
            BOWL_WIDTH * 0.5,
            BOWL_HEIGHT - BOWL_SHOULDER,
        )
        .map(place),
        rounded(BLOCK_TOP, BLOCK_HEIGHT, CORNER, CORNER).map(place),
    ]
}

/// The bowl and block outlines in `pose`.
pub(super) fn outlines(pose: Pose) -> [Outline; 2] {
    let [bowl, block] = resting();
    let [bowl_place, block_place] = pose.placements();
    [
        bowl.map(|point| bowl_place.apply(point)),
        block.map(|point| block_place.apply(point)),
    ]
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
