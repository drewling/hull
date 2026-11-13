use crate::{Runtime, RuntimeChange, RuntimeError};
use hull_core::{DecisionId, ProjectId};
use hull_store::{Store, StoreError};
use std::sync::{Arc, Mutex};
use tokio_util::task::TaskTracker;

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

pub(crate) async fn call<T, F>(
    tracker: &TaskTracker,
    store_handle: Arc<Mutex<Option<Store>>>,
    operation: F,
) -> Result<T, RuntimeError>
where
    T: Send + 'static,
    F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
{
    let store = store_handle
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerAdmissionFailed)?
        .as_ref()
        .cloned()
        .ok_or(RuntimeError::ShuttingDown)?;
    tracker
        .spawn_blocking(move || operation(store))
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
}
