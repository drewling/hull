use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::Global;

/// How long the first Quit press stays armed. It matches the lifetime of the toast that says so.
const SECOND_PRESS_WINDOW: Duration = Duration::from_secs(8);

#[derive(Clone, Default)]
pub(crate) struct QuitWarningState {
    first_press: Arc<Mutex<Option<Instant>>>,
    active_response: Arc<AtomicBool>,
    prompt_open: Arc<AtomicBool>,
    shutdown_started: Arc<AtomicBool>,
}

impl Global for QuitWarningState {}

impl QuitWarningState {
    pub(crate) fn response_active(&self) -> bool {
        self.active_response.load(Ordering::Acquire)
    }

    pub(crate) fn set_response_active(&self, active: bool) {
        self.active_response.store(active, Ordering::Release);
    }

    /// Returns true when this press follows another within the window; otherwise arms it.
    pub(crate) fn is_second_press(&self) -> bool {
        let mut first = self
            .first_press
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let confirmed = first.is_some_and(|at| at.elapsed() <= SECOND_PRESS_WINDOW);
        *first = (!confirmed).then(Instant::now);
        confirmed
    }

    pub(crate) fn begin_prompt(&self) -> bool {
        self.response_active()
            && self
                .prompt_open
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    pub(crate) fn end_prompt(&self) {
        self.prompt_open.store(false, Ordering::Release);
    }

    /// Returns true for the one path that owns the graceful host shutdown.
    pub(crate) fn begin_shutdown(&self) -> bool {
        self.shutdown_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::QuitWarningState;

    #[test]
    fn a_single_quit_press_only_arms_and_the_second_confirms() {
        let state = QuitWarningState::default();
        assert!(!state.is_second_press());
        assert!(state.is_second_press());
        assert!(!state.is_second_press(), "confirming resets the arm");
    }
}
