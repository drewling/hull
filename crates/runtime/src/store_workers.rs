use crate::{Runtime, RuntimeChange, RuntimeError};
use hull_core::{DecisionId, ProjectId};
use hull_store::{Store, StoreError};
use std::sync::{Arc, Mutex};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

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
            // An answered question saves the turn that resumes its seat.
            if decision.is_some() {
                scheduler.owe_reply();
            } else {
                scheduler.notify_one();
            }
            Ok(result)
        })
        .await
    }
}

impl Runtime {
    /// Tool-side Store call. `None` means the caller cancelled: before dispatch the write is
    /// skipped; once the tracked worker starts it runs to completion so shutdown can drain it.
    pub(crate) async fn cancellable_store_call<T, F>(
        &self,
        cancellation: &CancellationToken,
        operation: F,
    ) -> Result<Option<T>, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let worker_cancellation = cancellation.clone();
        let result = self
            .store_call(move |store| {
                if worker_cancellation.is_cancelled() {
                    return Ok(None);
                }
                operation(store).map(Some)
            })
            .await;
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        result
    }
}

pub(crate) async fn call<T, F>(
    tracker: &TaskTracker,
    store_handle: Arc<Mutex<Option<Store>>>,
    operation: F,
) -> Result<T, RuntimeError>
where
    T: Send + 'static,
    F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
{
    // Register before releasing the Store lock so shutdown cannot miss this worker.
    let worker = {
        let guard = store_handle
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerAdmissionFailed)?;
        let store = guard.as_ref().cloned().ok_or(RuntimeError::ShuttingDown)?;
        let worker = tracker.spawn_blocking(move || operation(store));
        drop(guard);
        worker
    };
    worker.await.map_err(|_| RuntimeError::StoreWorkerFailed)?
}
