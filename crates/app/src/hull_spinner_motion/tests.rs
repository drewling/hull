use super::{FRAME, LoaderMode, Point, outlines};

/// Points along every curve, so a bulge between endpoints counts.
fn points(mode: LoaderMode, cycles: f32) -> Vec<Point> {
    let mut points = Vec::new();
    for outline in outlines(mode.pose_at(cycles)) {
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
fn every_mode_stays_in_its_frame_and_never_jumps() {
    const STEPS: usize = 400;
    for mode in [
        LoaderMode::Thinking,
        LoaderMode::Working,
        LoaderMode::Compacting,
    ] {
        let mut previous = points(mode, 0.0);
        for step in 1..=2 * STEPS {
            let current = points(mode, step as f32 / STEPS as f32);
            for (&(x, y), &(from_x, from_y)) in current.iter().zip(&previous) {
                assert!(
                    (0.0..=FRAME).contains(&x) && (0.0..=FRAME).contains(&y),
                    "{mode:?} step {step} leaves the frame at {x}, {y}"
                );
                assert!(
                    (x - from_x).hypot(y - from_y) < 2.0,
                    "{mode:?} step {step} jumps from {from_x}, {from_y} to {x}, {y}"
                );
            }
            previous = current;
        }
    }
}

#[gpui::test]
fn a_moving_loader_redraws_no_view(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, IntoElement, Render, Window};
    struct Loading(usize);
    impl Render for Loading {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0 += 1;
            crate::hull_spinner::hull_spinner(16.0, false, cx)
        }
    }
    cx.update(crate::theme::init_test_app);
    let (view, window) = cx.add_window_view(|_, _| Loading(0));
    window.run_until_parked();
    let drawn = view.read_with(window, |view, _| view.0);
    window.update(|window, cx| window.simulate_next_frame(cx));
    window.run_until_parked();
    assert_eq!(view.read_with(window, |view, _| view.0), drawn);
}
