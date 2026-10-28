use crate::RuntimeError;
use hull_core::RunId;
use hull_store::{ProjectOperationRef, Store};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{Notify, Semaphore};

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
        self.call_inner(store_handle, None, operation).await
    }

    pub(crate) async fn call_for_run<T, F>(
        self: &Arc<Self>,
        store_handle: Arc<Mutex<Option<Store>>>,
        project_operation: ProjectOperationRef,
        run: RunId,
        operation: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
    {
        self.call_inner(store_handle, Some((project_operation, run)), operation)
            .await
    }

    async fn call_inner<T, F>(
        self: &Arc<Self>,
        store_handle: Arc<Mutex<Option<Store>>>,
        project_operation: Option<(ProjectOperationRef, RunId)>,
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
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .as_ref()
            .cloned()
            .ok_or(RuntimeError::ShuttingDown)?;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _permit = permit;
            // Entering the project gate takes a synchronous mutex that recovery
            // may hold while doing SQLite work. Keep that contention off Tokio
            // workers. If recovery closes admission before this closure starts,
            // entry fails here and the Store mutation is not run.
            let _operation_use = match project_operation {
                Some((project_operation, run)) => Some(
                    project_operation
                        .enter_run(&store, run)
                        .map_err(RuntimeError::Store)?,
                ),
                None => None,
            };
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
