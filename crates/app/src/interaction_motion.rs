use std::{rc::Rc, time::Duration};

use gpui::{SpringConfig, sampled_easing};

const SETTLING_EPSILON: f32 = 0.001;

pub(crate) const SMOOTH: SpringConfig = SpringConfig::new(157.9, 25.1, 1.0);
pub(crate) const SNAPPY: SpringConfig = SpringConfig::new(157.9, 21.4, 1.0);
pub(crate) fn smooth() -> (Duration, Rc<dyn Fn(f32) -> f32>) {
    let (duration, easing) = sampled_easing(SMOOTH, SETTLING_EPSILON);
    (duration, Rc::new(easing))
}

pub(crate) fn snappy() -> (Duration, Rc<dyn Fn(f32) -> f32>) {
    let (duration, easing) = sampled_easing(SNAPPY, SETTLING_EPSILON);
    (duration, Rc::new(easing))
}
