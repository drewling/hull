use crate::{Runtime, RuntimeChange, RuntimeError};
use hull_core::{DecisionId, ProjectId};
use hull_store::{Store, StoreError};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{Notify, Semaphore};

impl Runtime {
    /// Notify from the tracked worker after a committed mutation, even if its waiter is dropped.
    pub(super) async fn store_change<T, F>(
        &self,
        project: Option<ProjectId>,
        decision: Option<DecisionId>,
        operation: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        let changes = self.inner.changes.clone();
        let scheduler = self.inner.routine_scheduler_changed.clone();
        self.store_call(move |store| {
            let result = operation(store)?;
            drop(changes.send(RuntimeChange::Data { project, decision }));
            scheduler.notify_one();
            Ok(result)
        })
        .await
    }
}

/// Shared bounded blocking pool for synchronous Store operations and drain-tracked workers.
pub(crate) struct StoreWorkerPool {
    permits: Arc<Semaphore>,
    in_flight: AtomicUsize,
    changed: Notify,
}

impl StoreWorkerPool {
    pub(crate) fn new(concurrency: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(concurrency)),
            in_flight: AtomicUsize::new(0),
            changed: Notify::new(),
        }
    }

    pub(crate) async fn call<T, F>(
        self: &Arc<Self>,
        store_handle: Arc<Mutex<Option<Store>>>,
        operation: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
    {
        let guard = self.begin();
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let store = store_handle
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerAdmissionFailed)?
            .as_ref()
            .cloned()
            .ok_or(RuntimeError::ShuttingDown)?;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _permit = permit;
            operation(store)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn track<T, F>(self: &Arc<Self>, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, RuntimeError> + Send + 'static,
    {
        let guard = self.begin();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            operation()
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn wait_for_idle(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.in_flight.load(Ordering::Acquire) == 0 {
                return;
            }
            changed.await;
        }
    }

    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    fn begin(self: &Arc<Self>) -> StoreWorkerGuard {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        StoreWorkerGuard { pool: self.clone() }
    }
}

struct StoreWorkerGuard {
    pool: Arc<StoreWorkerPool>,
}

impl Drop for StoreWorkerGuard {
    fn drop(&mut self) {
        self.pool.in_flight.fetch_sub(1, Ordering::AcqRel);
        self.pool.changed.notify_waiters();
    }
}
