use std::{rc::Rc, time::Duration};

use gpui::{App, SpringConfig, Window, sampled_easing};
use gpui_kit::base::motion::{Transition, transition};

const SETTLING_EPSILON: f32 = 0.001;
pub(crate) const LOADER_ORBIT: Duration = Duration::from_secs(2);
pub(crate) const LOADER_TRAIL: Duration = Duration::from_secs(4);

pub(crate) fn loader_ease(progress: f32) -> f32 {
    gpui_kit::base::animation::cubic_bezier(0.25, 0.1, 0.25, 1.0)(progress)
}

pub(crate) const SMOOTH: SpringConfig = SpringConfig::new(157.9, 25.1, 1.0);
pub(crate) const SNAPPY: SpringConfig = SpringConfig::new(157.9, 21.4, 1.0);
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

pub(crate) fn snappy() -> (Duration, Rc<dyn Fn(f32) -> f32>) {
    let (duration, easing) = sampled_easing(SNAPPY, SETTLING_EPSILON);
    (duration, Rc::new(easing))
}
