use super::{ProjectId, RunId, RuntimeInner, SeatId, TaskId};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub(super) struct ActiveRun {
    pub(super) cancellation: CancellationToken,
    #[cfg(target_os = "macos")]
    pub(super) browser_worker: crate::project_mcp_config::DesktopWorkerSlot,
    #[cfg(target_os = "macos")]
    pub(super) desktop_worker: crate::project_mcp_config::DesktopWorkerSlot,
    /// Serializes a selected user correction with the loop's final boundary.
    pub(super) steering_gate: tokio::sync::Mutex<bool>,
    /// Cancels quick replies still being written when the turn closes that gate.
    pub(super) replies: CancellationToken,
    pub(super) owner: SeatId,
    pub(super) project: Option<ProjectId>,
    pub(super) task: Option<TaskId>,
    /// Store's queue projection, refreshed on admission and incoming deliveries.
    pub(super) next_call: std::sync::Mutex<hull_store::NextCallMessages>,
    pub(super) done: CancellationToken,
    pub(super) hook_diagnostics: std::sync::Mutex<Vec<crate::hooks::HookDiagnostic>>,
    pub(super) provisional_events: Option<mpsc::Sender<crate::ProvisionalOutput>>,
    pub(super) response_wakeup: std::sync::Mutex<Option<mpsc::Sender<()>>>,
    pub(super) response_committed: std::sync::atomic::AtomicBool,
    pub(super) live_response: Arc<std::sync::Mutex<Option<crate::ProvisionalOutput>>>,
    pub(super) output_sequence: Arc<std::sync::atomic::AtomicU64>,
}

impl ActiveRun {
    pub(super) fn wake_response_observer(&self) {
        if let Ok(mut observer) = self.response_wakeup.lock()
            && let Some(sender) = observer.as_ref()
            && matches!(
                sender.try_send(()),
                Err(mpsc::error::TrySendError::Closed(()))
            )
        {
            *observer = None;
        }
    }
}

pub(super) struct ActiveRunGuard {
    pub(super) inner: Arc<RuntimeInner>,
    pub(super) run: RunId,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        let removed = self
            .inner
            .active
            .lock()
            .ok()
            .and_then(|mut active| active.remove(&self.run));
        if let Some(active) = removed {
            self.inner
                .notify_queued_seat_messages((active.project, active.owner));
            self.inner.routine_scheduler_changed.notify_one();
        }
    }
}
