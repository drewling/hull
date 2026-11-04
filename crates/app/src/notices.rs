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
            .then_some("Hull is disconnected. Answers are disabled until it reconnects.")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toast_pauses_on_hover_or_focus_and_expires_after_four_active_seconds() {
        let now = Instant::now();
        let mut n = Notices::default();
        n.confirm_action("Saved", now);
        n.tick(now + Duration::from_secs(1));
        n.toast
            .as_mut()
            .unwrap()
            .set_hovered(true, now + Duration::from_secs(1));
        n.tick(now + Duration::from_secs(10));
        assert!(n.toast.is_some());
        n.toast
            .as_mut()
            .unwrap()
            .set_focused(true, now + Duration::from_secs(10));
        n.toast
            .as_mut()
            .unwrap()
            .set_hovered(false, now + Duration::from_secs(10));
        n.tick(now + Duration::from_secs(20));
        assert!(n.toast.is_some());
        n.toast
            .as_mut()
            .unwrap()
            .set_focused(false, now + Duration::from_secs(20));
        n.tick(now + Duration::from_secs(22));
        assert!(n.toast.is_some());
        n.tick(now + Duration::from_secs(23));
        assert!(n.toast.is_none());
    }
    #[test]
    fn own_action_confirmation_replaces_toast_but_never_clears_error_or_disconnect() {
        let now = Instant::now();
        let mut n = Notices {
            disconnected: true,
            error: Some("Couldn't save".into()),
            ..Notices::default()
        };
        n.confirm_action("Saved", now);
        n.confirm_action("Answer recorded", now);
        assert_eq!(n.toast.as_ref().unwrap().text, "Answer recorded");
        n.tick(now + Duration::from_secs(4));
        assert!(n.toast.is_none());
        assert_eq!(n.error.as_deref(), Some("Couldn't save"));
        assert!(n.banner().is_some());
        n.disconnected = false;
        assert!(n.banner().is_none());
    }
}
