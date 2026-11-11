use crate::RuntimeError;
use hull_store::Store;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::task::TaskTracker;

#[derive(Default)]
pub(crate) struct CompletionHandles(Mutex<Vec<JoinHandle<()>>>);

impl CompletionHandles {
    pub(crate) fn register(&self, handle: JoinHandle<()>) -> Result<(), RuntimeError> {
        self.0
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .push(handle);
        Ok(())
    }

    pub(crate) async fn drain(&self) -> Result<(), RuntimeError> {
        let handles =
            std::mem::take(&mut *self.0.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?);
        for handle in handles {
            handle.await.map_err(|_| RuntimeError::StoreWorkerFailed)?;
        }
        Ok(())
    }
}

pub(crate) async fn call<T, F>(
    tasks: TaskTracker,
    completion_handles: Arc<CompletionHandles>,
    store_handle: Arc<Mutex<Option<Store>>>,
    operation: F,
) -> Result<T, RuntimeError>
where
    T: Send + 'static,
    F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
{
    let store = store_handle
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
        .as_ref()
        .cloned()
        .ok_or(RuntimeError::ShuttingDown)?;
    let (completed, result) = tokio::sync::oneshot::channel();
    let handle = tasks.spawn_blocking(move || {
        let _ = completed.send(operation(store));
    });
    completion_handles.register(handle)?;
    result.await.map_err(|_| RuntimeError::StoreWorkerFailed)?
}

pub(crate) async fn blocking<T, F>(
    tasks: TaskTracker,
    completion_handles: Arc<CompletionHandles>,
    operation: F,
) -> Result<T, RuntimeError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, RuntimeError> + Send + 'static,
{
    let (completed, result) = tokio::sync::oneshot::channel();
    let handle = tasks.spawn_blocking(move || {
        let _ = completed.send(operation());
    });
    completion_handles.register(handle)?;
    result.await.map_err(|_| RuntimeError::StoreWorkerFailed)?
}
