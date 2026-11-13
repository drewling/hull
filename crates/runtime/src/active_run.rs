use super::{ProjectId, RunId, RuntimeInner, SeatId};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(super) struct ActiveRun {
    pub(super) cancellation: CancellationToken,
    pub(super) owner: SeatId,
    pub(super) project: Option<ProjectId>,
    pub(super) done: CancellationToken,
}

pub(super) struct ActiveRunGuard {
    pub(super) inner: Arc<RuntimeInner>,
    pub(super) run: RunId,
    pub(super) active: Arc<ActiveRun>,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        let removed = self.inner.active.lock().ok().and_then(|mut active| {
            active
                .get(&self.run)
                .is_some_and(|entry| Arc::ptr_eq(entry, &self.active))
                .then(|| active.remove(&self.run))
                .flatten()
        });
        if let Some(active) = removed {
            self.inner
                .notify_queued_seat_messages((active.project, active.owner));
        }
        self.inner.changed.notify_waiters();
    }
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
