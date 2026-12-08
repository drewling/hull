use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::Global;

#[derive(Clone, Default)]
pub(crate) struct QuitWarningState {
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
