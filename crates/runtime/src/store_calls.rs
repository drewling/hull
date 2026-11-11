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
            if completed.send(operation()).is_err() {
                tracing::debug!("Store worker caller dropped before completion");
            }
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
            {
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
            }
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
    use super::{CompletionHandles, Store};
    use crate::{Runtime, RuntimeError, ShutdownMode};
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
                assert!(started.send(()).is_ok());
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
                    assert!(waiter_started.send(()).is_ok());
                }
                result
            })
            .await
        });
        waiter_started_receiver.await.unwrap();
        waiter.abort();
        assert!(waiter.await.is_err_and(|error| error.is_cancelled()));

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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_waits_for_admitted_store_call_before_closing_store_handle() {
        let directory = tempfile::tempdir().unwrap();
        let store_path = directory.path().join("store.sqlite");
        let store = Store::open(&store_path).unwrap();
        let runtime = Runtime::new(
            store,
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let store_handle = runtime.inner.store.clone();
        let (store_locked, store_locked_receiver) = mpsc::channel();
        let (release_store, wait_to_release_store) = mpsc::channel();
        let store_holder = std::thread::spawn(move || {
            let _store = store_handle.lock().unwrap();
            assert!(store_locked.send(()).is_ok());
            assert!(wait_to_release_store.recv().is_ok());
        });
        store_locked_receiver.recv().unwrap();

        let caller_runtime = runtime.clone();
        let (call_pending, call_pending_receiver) = tokio::sync::oneshot::channel();
        let call = tokio::spawn(async move {
            let call = caller_runtime
                .store_call(move |store| store.run_record(None, hull_core::RunId::new()));
            tokio::pin!(call);
            let mut call_pending = Some(call_pending);
            std::future::poll_fn(|context| {
                let result = call.as_mut().poll(context);
                if result.is_pending()
                    && let Some(call_pending) = call_pending.take()
                {
                    assert!(call_pending.send(()).is_ok());
                }
                result
            })
            .await
        });
        call_pending_receiver.await.unwrap();

        let shutdown_runtime = runtime.clone();
        let (shutdown_pending, shutdown_pending_receiver) = tokio::sync::oneshot::channel();
        let shutdown = tokio::spawn(async move {
            let shutdown = shutdown_runtime.shutdown(ShutdownMode::Drain);
            tokio::pin!(shutdown);
            let mut shutdown_pending = Some(shutdown_pending);
            std::future::poll_fn(|context| {
                let result = shutdown.as_mut().poll(context);
                if result.is_pending()
                    && let Some(shutdown_pending) = shutdown_pending.take()
                {
                    assert!(shutdown_pending.send(()).is_ok());
                }
                result
            })
            .await
        });
        shutdown_pending_receiver.await.unwrap();
        assert!(
            runtime
                .inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(!shutdown.is_finished());

        release_store.send(()).unwrap();
        store_holder.join().unwrap();
        assert!(call.await.unwrap().unwrap().is_none());
        shutdown.await.unwrap().unwrap();
        drop(runtime);
        drop(Store::open(store_path).unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_tracked_project_operation_keeps_gate_until_shutdown_joins_it() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(
            Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let project = hull_core::ProjectId::new();
        let worker_runtime = runtime.clone();
        let operation_runtime = worker_runtime.clone();
        let (started, started_receiver) = oneshot::channel();
        let (release, wait_for_release) = oneshot::channel();
        let caller = tokio::spawn(async move {
            worker_runtime
                .tracked_future(async move {
                    let _gate = operation_runtime.project_write_lock(project).await;
                    assert!(started.send(()).is_ok());
                    assert!(wait_for_release.await.is_ok());
                })
                .await
        });
        started_receiver.await.unwrap();
        caller.abort();
        assert!(caller.await.is_err_and(|error| error.is_cancelled()));

        let competing_runtime = runtime.clone();
        let (waiting, waiting_receiver) = oneshot::channel();
        let competitor = tokio::spawn(async move {
            let gate = competing_runtime.project_write_lock(project);
            tokio::pin!(gate);
            let mut waiting = Some(waiting);
            std::future::poll_fn(|context| {
                let result = gate.as_mut().poll(context);
                if result.is_pending()
                    && let Some(waiting) = waiting.take()
                {
                    assert!(waiting.send(()).is_ok());
                }
                result
            })
            .await
        });
        waiting_receiver.await.unwrap();

        let shutdown_runtime = runtime.clone();
        let (shutdown_started, shutdown_started_receiver) = oneshot::channel();
        let shutdown = tokio::spawn(async move {
            let shutdown = shutdown_runtime.shutdown(ShutdownMode::Drain);
            tokio::pin!(shutdown);
            let mut started = Some(shutdown_started);
            std::future::poll_fn(|context| {
                let result = shutdown.as_mut().poll(context);
                if result.is_pending()
                    && let Some(started) = started.take()
                {
                    assert!(started.send(()).is_ok());
                }
                result
            })
            .await
        });
        shutdown_started_receiver.await.unwrap();
        assert!(!shutdown.is_finished());
        release.send(()).unwrap();
        competitor.await.unwrap();
        shutdown.await.unwrap().unwrap();
    }
}
