//! Toolkit-independent lifecycle for own-action confirmations and persistent failures.
use std::time::{Duration, Instant};

pub(crate) struct ActionToast {
    pub text: String,
    remaining: Duration,
    last_tick: Instant,
    hovered: bool,
    focused: bool,
}
impl ActionToast {
    fn new(text: String, now: Instant) -> Self {
        Self {
            text,
            remaining: Duration::from_secs(4),
            last_tick: now,
            hovered: false,
            focused: false,
        }
    }
    fn tick(&mut self, now: Instant) {
        if !self.hovered && !self.focused {
            self.remaining = self
                .remaining
                .saturating_sub(now.saturating_duration_since(self.last_tick));
        }
        self.last_tick = now.max(self.last_tick);
    }
    pub fn set_hovered(&mut self, hovered: bool, now: Instant) {
        self.tick(now);
        self.hovered = hovered;
    }
    pub fn set_focused(&mut self, focused: bool, now: Instant) {
        self.tick(now);
        self.focused = focused;
    }
}
#[derive(Default)]
pub(crate) struct Notices {
    pub toast: Option<ActionToast>,
    pub disconnected: bool,
    pub error: Option<String>,
}
impl Notices {
    pub fn confirm_action(&mut self, text: impl Into<String>, now: Instant) {
        self.toast = Some(ActionToast::new(text.into(), now));
    }
    pub fn tick(&mut self, now: Instant) {
        if let Some(toast) = &mut self.toast {
            toast.tick(now);
            if toast.remaining.is_zero() {
                self.toast = None;
            }
        }
    }
    pub fn banner(&self) -> Option<&'static str> {
        self.disconnected
            .then_some("Runtime disconnected. Answers are disabled until reconnect.")
    }
}
#[cfg(test)]
mod tests {
    


}
