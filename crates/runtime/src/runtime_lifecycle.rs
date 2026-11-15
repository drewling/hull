//! Runtime admission, cancellation, and shutdown lifecycle.

use super::{RunId, RunState, Runtime, RuntimeError, ShutdownMode, close_mcp_sessions};
use std::sync::PoisonError;
use tokio_util::task::task_tracker::TaskTrackerToken;

/// Holds shutdown open until the admitted public operation finishes.
pub(super) struct RuntimeOperationGuard {
    _token: TaskTrackerToken,
}

impl Runtime {
    /// Stops new work, cancels or drains active generations, waits for admitted blocking work,
    /// then closes Runtime-owned MCP sessions and releases Store.
    ///
    /// # Errors
    /// Returns an error if shutdown bookkeeping or MCP closure fails.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<(), RuntimeError> {
        // Admission closes under the same lock that hands out operation tokens, so no token can
        // appear once the tracker is closed and shutdown starts waiting on it.
        *self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.stop_routine_scheduler().await?;
        self.inner.operations.close();
        let finished = self.inner.operations.wait();
        tokio::pin!(finished);
        loop {
            let registered = self.inner.run_registered.notified();
            tokio::pin!(registered);
            registered.as_mut().enable();
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .iter()
                .map(|(id, run)| (*id, run.clone()))
                .collect::<Vec<_>>();
            if mode == ShutdownMode::CancelActive {
                for (_, run) in &active {
                    run.cancellation.cancel();
                }
                for (id, run) in &active {
                    run.done.cancelled().await;
                    let id = *id;
                    let project = run.project;
                    let record = self
                        .store_call(move |store| store.run_record(project, id))
                        .await?;
                    if record.is_some_and(|record| record.state == RunState::Running) {
                        self.wait_for_store_calls().await;
                        return Err(RuntimeError::StoreWorkerFailed);
                    }
                }
            }
            // Operations and detached turns all hold tracker tokens, so this ends only when every
            // admitted operation and turn is done; a run registered late wakes another pass.
            tokio::select! {
                () = &mut finished => break,
                () = &mut registered => {}
            }
        }
        self.wait_for_store_calls().await;
        self.inner.shell_tasks.shutdown().await;
        self.close_host_mcp_sessions().await?;
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take();
        drop(store);
        Ok(())
    }

    async fn close_host_mcp_sessions(&self) -> Result<(), RuntimeError> {
        let mut sessions = self.inner.mcp_sessions.clone();
        if let Ok(contexts) = self.inner.project_host_contexts.read() {
            sessions.extend(
                contexts
                    .values()
                    .flat_map(|context| context.mcp_sessions.iter().cloned()),
            );
        }
        close_mcp_sessions(&sessions)
            .await
            .map_err(|_| RuntimeError::McpShutdown)
    }

    /// Cancels an active run and waits for durable finalization and process cleanup.
    ///
    /// # Errors
    /// Returns an error if the run is not active or cancellation cannot be persisted.
    pub async fn cancel(&self, run: RunId) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::RunNotActive)?;
        active.cancellation.cancel();
        active.done.cancelled().await;
        self.wait_for_store_calls().await;
        let project = active.project;
        let record = self
            .store_call(move |store| store.run_record(project, run))
            .await?;
        match record.map(|record| record.state) {
            Some(RunState::Cancelled) | None => Ok(()),
            Some(RunState::Running) => Err(RuntimeError::StoreWorkerFailed),
            Some(_) => Err(RuntimeError::RunNotActive),
        }
    }

    pub(super) fn begin_public_operation(&self) -> Result<RuntimeOperationGuard, RuntimeError> {
        let shutting_down = self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *shutting_down {
            return Err(RuntimeError::ShuttingDown);
        }
        Ok(RuntimeOperationGuard {
            _token: self.inner.operations.token(),
        })
    }

    async fn wait_for_store_calls(&self) {
        loop {
            self.inner.store_workers.wait().await;
            // A new worker may start after the tracker became empty but before this waiter resumed.
            if self.inner.store_workers.is_empty() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn store_idle_barrier_waits_for_worker_started_before_waiter_resumes() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(
            hull_store::Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let tracker = runtime.inner.store_workers.clone();
        let (started_a, started_a_rx) = std::sync::mpsc::channel();
        let (release_a, release_a_rx) = std::sync::mpsc::channel();
        tracker.spawn_blocking(move || {
            started_a.send(()).unwrap();
            release_a_rx.recv().unwrap();
        });
        started_a_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let runtime_for_wait = runtime.clone();
        let waiter = tokio::spawn(async move { runtime_for_wait.wait_for_store_calls().await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        release_a.send(()).unwrap();
        // Keep this current-thread executor from polling the woken waiter until B is tracked.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !tracker.is_empty() {
            assert!(Instant::now() < deadline, "first worker did not exit");
            std::thread::yield_now();
        }
        let (started_b, started_b_rx) = std::sync::mpsc::channel();
        let (release_b, release_b_rx) = std::sync::mpsc::channel();
        tracker.spawn_blocking(move || {
            started_b.send(()).unwrap();
            release_b_rx.recv().unwrap();
        });
        started_b_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "barrier must also wait for B");
        release_b.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .unwrap()
            .unwrap();
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
