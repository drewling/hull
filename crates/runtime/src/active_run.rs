use super::{CommitReceipt, ProjectId, RunId, RuntimeInner, SeatId};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(super) struct ActiveRun {
    pub(super) cancellation: CancellationToken,
    pub(super) owner: SeatId,
    pub(super) project: Option<ProjectId>,
    pub(super) cancellation_committed: Arc<AtomicBool>,
    pub(super) cancellation_receipt: Arc<Mutex<Option<CommitReceipt>>>,
    pub(super) terminal_persisted: Arc<AtomicBool>,
    pub(super) provider_stopped: Arc<AtomicBool>,
    pub(super) provider_stopped_notify: Arc<Notify>,
    pub(super) generation_finished: Arc<AtomicBool>,
    pub(super) cancel_waiters: Arc<AtomicUsize>,
    pub(super) finalization: Arc<AsyncMutex<()>>,
}

pub(super) struct RunReservation {
    pub(super) inner: Arc<RuntimeInner>,
    pub(super) run: RunId,
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if let Ok(mut reservations) = self.inner.reservations.lock() {
            reservations.remove(&self.run);
        }
        self.inner.changed.notify_waiters();
    }
}

pub(super) struct ActiveRunGuard {
    pub(super) inner: Arc<RuntimeInner>,
    pub(super) run: RunId,
    pub(super) provider_stopped: Arc<AtomicBool>,
    pub(super) provider_stopped_notify: Arc<Notify>,
    pub(super) generation_finished: Arc<AtomicBool>,
    pub(super) cancel_waiters: Arc<AtomicUsize>,
    pub(super) finalization: Arc<AsyncMutex<()>>,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        self.provider_stopped.store(true, Ordering::Release);
        self.provider_stopped_notify.notify_waiters();
        self.generation_finished.store(true, Ordering::Release);
        let removed_key = if self.cancel_waiters.load(Ordering::Acquire) == 0 {
            self.inner.active.lock().ok().and_then(|mut active| {
                let same_run = active
                    .get(&self.run)
                    .is_some_and(|active| Arc::ptr_eq(&active.finalization, &self.finalization));
                same_run
                    .then(|| active.remove(&self.run))
                    .flatten()
                    .map(|active| (active.project, active.owner))
            })
        } else {
            None
        };
        if let Some(key) = removed_key {
            self.inner.notify_queued_seat_messages(key);
        }
        self.inner.changed.notify_one();
    }
}
