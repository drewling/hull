//! Runtime admission, cancellation, and shutdown lifecycle.

use super::{
    ActiveRun, RunId, RunState, Runtime, RuntimeError, RuntimeInner, ShutdownMode,
    close_mcp_sessions,
};
use std::sync::{Arc, atomic::Ordering};

pub(super) struct RuntimeOperationGuard {
    pub(super) inner: Arc<RuntimeInner>,
}

struct CancelWaiterGuard {
    inner: Arc<RuntimeInner>,
    run: RunId,
    active_run: ActiveRun,
}

impl Drop for CancelWaiterGuard {
    fn drop(&mut self) {
        let Ok(mut active_runs) = self.inner.active.lock() else {
            return;
        };
        let previous = self.active_run.cancel_waiters.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |waiters| waiters.checked_sub(1),
        );
        if previous != Ok(1) || !self.active_run.generation_finished.load(Ordering::Acquire) {
            return;
        }
        let same_run = active_runs
            .get(&self.run)
            .is_some_and(|active| Arc::ptr_eq(&active.finalization, &self.active_run.finalization));
        let removed_key = same_run
            .then(|| active_runs.remove(&self.run))
            .flatten()
            .map(|active| (active.project, active.owner));
        drop(active_runs);
        if let Some(key) = removed_key {
            self.inner.notify_queued_seat_messages(key);
            self.inner.changed.notify_waiters();
        }
    }
}

impl Drop for RuntimeOperationGuard {
    fn drop(&mut self) {
        self.inner
            .active_public_operations
            .fetch_sub(1, Ordering::AcqRel);
        self.inner.changed.notify_waiters();
    }
}

impl Runtime {
    /// Stops new work, cancels or drains active generations, waits for all admitted Store calls
    /// and their blocking workers to finish, then closes Runtime-owned MCP sessions.
    ///
    /// After success, Runtime has joined every admitted Store worker and released its Store handle.
    /// The coordinator may be reopened while Runtime clones still exist, provided the caller has
    /// dropped any separately held Store clone.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if cancellation persistence or active-run
    /// bookkeeping fails, or an MCP shutdown error if a session cannot close.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<(), RuntimeError> {
        {
            let _admission = self
                .inner
                .admission_gate
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            self.inner.shutting_down.store(true, Ordering::Release);
        }
        self.stop_routine_scheduler().await?;
        loop {
            let changed = self.inner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();

            if mode == ShutdownMode::CancelActive {
                let active = self
                    .inner
                    .active
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .iter()
                    .map(|(run, active)| (*run, active.clone()))
                    .collect::<Vec<_>>();
                for (run, active) in active {
                    if active.cancellation_committed.load(Ordering::Acquire)
                        || active.terminal_persisted.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    let finalization = active.finalization.clone();
                    let _finalization = finalization.lock().await;
                    let active = self
                        .inner
                        .active
                        .lock()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?
                        .get(&run)
                        .cloned()
                        .filter(|active| Arc::ptr_eq(&active.finalization, &finalization));
                    let Some(active) = active else {
                        continue;
                    };
                    if active.cancellation_committed.load(Ordering::Acquire)
                        || active.terminal_persisted.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    if let Err(error) = self.cancel_persisted(run, &active).await {
                        self.wait_for_store_calls().await;
                        return Err(error);
                    }
                }
            }

            let active_empty = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .is_empty();
            let reservations_empty = self
                .inner
                .reservations
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .is_empty();
            let operations_finished =
                self.inner.active_public_operations.load(Ordering::Acquire) == 0;
            if active_empty && reservations_empty && operations_finished {
                break;
            }
            changed.await;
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

    /// Cancels an active run and waits for the provider to stop.
    ///
    /// # Errors
    /// Returns an error if the run is not active or cancellation cannot be persisted.
    pub async fn cancel(&self, run: RunId) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let initial_active = {
            let active_runs = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let active = active_runs
                .get(&run)
                .cloned()
                .ok_or(RuntimeError::RunNotActive)?;
            active.cancel_waiters.fetch_add(1, Ordering::AcqRel);
            active
        };
        let _cancel_waiter = CancelWaiterGuard {
            inner: self.inner.clone(),
            run,
            active_run: initial_active.clone(),
        };
        let finalization = initial_active.finalization.clone();
        let finalization_guard = finalization.lock().await;
        if initial_active
            .cancellation_committed
            .load(Ordering::Acquire)
        {
            drop(finalization_guard);
            wait_for_provider_stop(&initial_active).await;
            self.inner.shell_tasks.finish_run(run).await;
            self.wait_for_store_calls().await;
            drop(_cancel_waiter);
            self.wait_until_run_inactive(run).await?;
            drop(
                self.inner
                    .changes
                    .send(crate::RuntimeChange::Run(crate::RunChange {
                        project: initial_active.project,
                        owner: initial_active.owner,
                        run,
                        state: Some(RunState::Cancelled),
                    })),
            );
            self.inner.routine_scheduler_changed.notify_one();
            return Ok(());
        }
        let active = {
            let active_runs = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            match active_runs.get(&run) {
                Some(active) if Arc::ptr_eq(&active.finalization, &finalization) => active.clone(),
                Some(_) => return Err(RuntimeError::RunNotActive),
                None => {
                    if initial_active.terminal_persisted.load(Ordering::Acquire) {
                        return Err(RuntimeError::RunNotActive);
                    }
                    // The generation future may have been dropped while a spawn_blocking Store
                    // worker continued. Keep the active snapshot captured before waiting for
                    // finalization so cancellation can still settle the durable run state.
                    initial_active
                }
            }
        };
        let result = self.cancel_persisted(run, &active).await;
        drop(finalization_guard);
        result?;
        wait_for_provider_stop(&active).await;
        self.inner.shell_tasks.finish_run(run).await;
        self.wait_for_store_calls().await;
        drop(_cancel_waiter);
        self.wait_until_run_inactive(run).await?;
        drop(
            self.inner
                .changes
                .send(crate::RuntimeChange::Run(crate::RunChange {
                    project: active.project,
                    owner: active.owner,
                    run,
                    state: Some(RunState::Cancelled),
                })),
        );
        self.inner.routine_scheduler_changed.notify_one();
        Ok(())
    }

    async fn cancel_persisted(&self, run: RunId, active: &ActiveRun) -> Result<(), RuntimeError> {
        let owner = active.owner;
        let project = active.project;
        let changes = self.inner.changes.clone();
        self.store_call(move |store| {
            store.finish_run(run, RunState::Cancelled, owner, None)?;
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project,
                owner,
                run,
                state: None,
            })));
            Ok(())
        })
        .await?;
        active.cancellation_committed.store(true, Ordering::Release);
        active.terminal_persisted.store(true, Ordering::Release);
        active.cancellation.cancel();
        Ok(())
    }

    pub(super) async fn wait_until_run_inactive(&self, run: RunId) -> Result<(), RuntimeError> {
        loop {
            let changed = self.inner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .contains_key(&run);
            if !active {
                return Ok(());
            }
            changed.await;
        }
    }

    pub(super) fn begin_public_operation(&self) -> Result<RuntimeOperationGuard, RuntimeError> {
        let _admission = self
            .inner
            .admission_gate
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if self.inner.shutting_down.load(Ordering::Acquire) {
            return Err(RuntimeError::ShuttingDown);
        }
        self.inner
            .active_public_operations
            .fetch_add(1, Ordering::AcqRel);
        let guard = RuntimeOperationGuard {
            inner: self.inner.clone(),
        };
        Ok(guard)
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

async fn wait_for_provider_stop(active: &ActiveRun) {
    loop {
        let notified = active.provider_stopped_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if active.provider_stopped.load(Ordering::Acquire) {
            return;
        }
        notified.await;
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
