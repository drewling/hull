use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::Global;

#[derive(Clone, Default)]
pub(crate) struct QuitWarningState {
    active_response: Arc<AtomicBool>,
    prompt_open: Arc<AtomicBool>,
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
}

#[cfg(test)]
mod tests {
    use super::QuitWarningState;

    #[test]
    fn quit_prompt_is_reserved_once_only_while_a_response_is_active() {
        let state = QuitWarningState::default();

        assert!(!state.begin_prompt());
        state.set_response_active(true);
        assert!(state.begin_prompt());
        assert!(!state.begin_prompt());

        state.end_prompt();
        assert!(state.begin_prompt());
        state.end_prompt();
        state.set_response_active(false);
        assert!(!state.begin_prompt());
    }
}
