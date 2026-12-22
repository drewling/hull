use super::{FRAME, Point, outlines, pose_at};

/// Points along every curve, so a bulge between endpoints counts.
fn points(hops: f32) -> Vec<Point> {
    let mut points = Vec::new();
    for outline in outlines(pose_at(hops)) {
        let mut from = outline.start;
        for (a, b, end) in outline.curves {
            points.extend((1..=8).map(|step| {
                let t = step as f32 / 8.0;
                let u = 1.0 - t;
                let mix = |from: f32, a: f32, b: f32, end: f32| {
                    u * u * u * from + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * end
                };
                (mix(from.0, a.0, b.0, end.0), mix(from.1, a.1, b.1, end.1))
            }));
            from = end;
        }
    }
    points
}

#[test]
fn hop_stays_in_its_frame_and_never_jumps_between_frames() {
    const STEPS: usize = 400;
    let mut previous = points(0.0);
    for step in 1..=2 * STEPS {
        let current = points(step as f32 / STEPS as f32);
        for (&(x, y), &(from_x, from_y)) in current.iter().zip(&previous) {
            assert!(
                (0.0..=FRAME).contains(&x) && (0.0..=FRAME + 0.01).contains(&y),
                "step {step} leaves the frame at {x}, {y}"
            );
            assert!(
                (x - from_x).hypot(y - from_y) < 2.0,
                "step {step} jumps from {from_x}, {from_y} to {x}, {y}"
            );
        }
        previous = current;
    }
}
