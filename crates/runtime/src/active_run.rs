use super::{ProjectId, RunId, RuntimeInner, SeatId, TaskId};
use std::sync::Arc;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub(super) struct ActiveRun {
    pub(super) cancellation: CancellationToken,
    /// Set when quitting Hull is what cancelled the turn, so it ends Interrupted, not Stopped.
    pub(super) quit: std::sync::atomic::AtomicBool,
    #[cfg(target_os = "macos")]
    pub(super) desktop_worker: crate::project_mcp_config::DesktopWorkerSlot,
    /// Serializes a selected user correction with the loop's final boundary.
    pub(super) steering_gate: tokio::sync::Mutex<bool>,
    /// Cancels quick replies still being written when the turn closes that gate.
    pub(super) replies: CancellationToken,
    pub(super) owner: SeatId,
    pub(super) project: Option<ProjectId>,
    pub(super) task: Option<TaskId>,
    pub(super) done: CancellationToken,
    pub(super) hook_diagnostics: std::sync::Mutex<Vec<crate::hooks::HookDiagnostic>>,
    /// Wakes live-reply observers; the value counts the replies saved so far.
    pub(super) response_changed: watch::Sender<u64>,
    pub(super) live_response: Arc<std::sync::Mutex<Option<crate::ProvisionalOutput>>>,
    pub(super) output_sequence: Arc<std::sync::atomic::AtomicU64>,
    /// The route and effort this turn was admitted with.
    pub(super) request: std::sync::OnceLock<(crate::Route, Option<hull_providers::ProviderEffort>)>,
}

pub(super) struct ActiveRunGuard {
    pub(super) inner: Arc<RuntimeInner>,
    pub(super) run: RunId,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        let removed = self.inner.active.lock().ok().and_then(|mut active| {
            // Before the run stops counting: a result saved during this turn, or one that found
            // the seat busy, is due once it ends. The scan this wakes waits on this lock, so it
            // finds the seat free.
            self.inner.routine_scheduler_changed.owe_reply();
            active.remove(&self.run)
        });
        if let Some(active) = removed {
            self.inner
                .notify_queued_seat_messages((active.project, active.owner));
        }
    }
}
