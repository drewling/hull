use std::{rc::Rc, time::Duration};

use gpui::{App, SpringConfig, Window, sampled_easing};
use gpui_kit::base::motion::{Transition, transition};

const SETTLING_EPSILON: f32 = 0.001;
pub(crate) const LOADER_ROCK: Duration = Duration::from_millis(2600);
pub(crate) const LOADER_HOP: Duration = Duration::from_millis(1600);
pub(crate) const LOADER_PRESS: Duration = Duration::from_millis(1500);
/// One pass of the shimmer over a running activity label.
pub(crate) const LABEL_SWEEP: Duration = Duration::from_secs(2);

/// Critically damped, 0.35s perceptual duration: stiffness (2π/0.35)², damping 2·(2π/0.35).
pub(crate) const SMOOTH: SpringConfig = SpringConfig::new(322.3, 35.9, 1.0);
pub(crate) fn smooth() -> (Duration, Rc<dyn Fn(f32) -> f32>) {
    let (duration, easing) = sampled_easing(SMOOTH, SETTLING_EPSILON);
    (duration, Rc::new(easing))
}

pub(crate) fn panel_progress(
    id: &'static str,
    expanded: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let (duration, easing) = smooth();
    transition(
        id,
        if expanded { 1.0_f32 } else { 0.0 },
        Transition::new(duration).ease(move |progress| easing(progress)),
        window,
        cx,
    )
    .clamp(0., 1.)
}
