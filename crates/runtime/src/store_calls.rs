use crate::RuntimeError;
use hull_store::Store;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio_util::task::TaskTracker;

#[derive(Default)]
struct CompletionState {
    closed: bool,
    in_flight: usize,
    failed: bool,
}

#[derive(Default)]
pub(crate) struct CompletionHandles {
    state: Mutex<CompletionState>,
    changed: Notify,
}

impl CompletionHandles {
    fn spawn_blocking<T, F>(
        self: &Arc<Self>,
        tasks: &TaskTracker,
        operation: F,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<T, RuntimeError>>, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, RuntimeError> + Send + 'static,
    {
        let mut state = self
            .state
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if state.closed {
            return Err(RuntimeError::ShuttingDown);
        }
        state.in_flight += 1;
        let (completed, result) = tokio::sync::oneshot::channel();
        let completion = self.clone();
        tasks.spawn_blocking(move || {
            let _guard = CompletionGuard(completion);
            let _ = completed.send(operation());
        });
        drop(state);
        Ok(result)
    }

    pub(crate) fn close_admission(&self) -> Result<(), RuntimeError> {
        self.state
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .closed = true;
        Ok(())
    }

    pub(crate) async fn drain(&self) -> Result<(), RuntimeError> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let mut state = self
                .state
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if state.in_flight == 0 {
                if state.failed {
                    state.failed = false;
                    return Err(RuntimeError::StoreWorkerFailed);
                }
                return Ok(());
            }
            drop(state);
            changed.await;
        }
    }
}

struct CompletionGuard(Arc<CompletionHandles>);

impl Drop for CompletionGuard {
    fn drop(&mut self) {
        match self.0.state.lock() {
            Ok(mut state) => {
                state.in_flight -= 1;
                if std::thread::panicking() {
                    state.failed = true;
                }
            }
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.in_flight = state.in_flight.saturating_sub(1);
                state.failed = true;
            }
        }
        self.0.changed.notify_waiters();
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
    completion_handles
        .spawn_blocking(&tasks, move || {
            let store = store_handle
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .as_ref()
                .cloned()
                .ok_or(RuntimeError::ShuttingDown)?;
            operation(store)
        })?
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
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
    completion_handles
        .spawn_blocking(&tasks, operation)?
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
}

#[cfg(test)]
mod tests {
    use super::CompletionHandles;
    use crate::RuntimeError;
    use std::future::Future;
    use std::sync::{Arc, mpsc};
    use tokio::sync::oneshot;
    use tokio_util::task::TaskTracker;

    #[tokio::test]
    async fn dropped_drain_waiter_does_not_hide_running_blocking_work() {
        let completions = Arc::new(CompletionHandles::default());
        let tasks = TaskTracker::new();
        let (started, started_receiver) = oneshot::channel();
        let (release, wait_for_release) = mpsc::channel();
        let result = completions
            .spawn_blocking(&tasks, move || {
                let _ = started.send(());
                wait_for_release
                    .recv()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                Ok(())
            })
            .unwrap();
        started_receiver.await.unwrap();
        completions.close_admission().unwrap();

        let waiter_completions = completions.clone();
        let (waiter_started, waiter_started_receiver) = oneshot::channel();
        let waiter = tokio::spawn(async move {
            let drain = waiter_completions.drain();
            tokio::pin!(drain);
            let mut waiter_started = Some(waiter_started);
            std::future::poll_fn(|context| {
                let result = drain.as_mut().poll(context);
                if result.is_pending()
                    && let Some(waiter_started) = waiter_started.take()
                {
                    let _ = waiter_started.send(());
                }
                result
            })
            .await
        });
        waiter_started_receiver.await.unwrap();
        waiter.abort();
        let _ = waiter.await;

        let mut drain = Box::pin(completions.drain());
        tokio::select! {
            result = &mut drain => panic!("drain returned while blocking work was active: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        release.send(()).unwrap();
        result.await.unwrap().unwrap();
        drain.await.unwrap();
    }

    #[tokio::test]
    async fn closed_blocking_admission_rejects_new_work() {
        let completions = Arc::new(CompletionHandles::default());
        let tasks = TaskTracker::new();
        completions.close_admission().unwrap();

        let result = completions.spawn_blocking(&tasks, || Ok(()));
        assert!(matches!(result, Err(RuntimeError::ShuttingDown)));
        assert_eq!(completions.state.lock().unwrap().in_flight, 0);
    }
}
