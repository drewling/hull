//! Runtime admission, cancellation, and shutdown lifecycle.

#[cfg(test)]
use super::RuntimeTestGate;
use super::{
    ActiveRun, CommandId, CommandReceipt, RunId, RunState, Runtime, RuntimeError, RuntimeInner,
    ShutdownMode, ShutdownReport, close_mcp_sessions,
};
use hull_store::HostConversationTurn;
#[cfg(test)]
use std::sync::Mutex;
use std::sync::{Arc, atomic::Ordering};

pub(super) struct RuntimeOperationGuard {
    inner: Arc<RuntimeInner>,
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
            .map(|active| (active.project, active.fence.seat));
        drop(active_runs);
        if let Some(key) = removed_key {
            self.inner.notify_queued_seat_messages(key);
            self.inner.changed.notify_one();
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
    /// Reads the durable host turn for a command after previously tracked Store workers finish.
    ///
    /// Call this only after the App's send future has completed. `Ok(None)` means no matching
    /// row was visible after the Store worker barrier; it does not imply anything about provider
    /// execution or outcome.
    ///
    /// # Errors
    /// Returns an error if shutdown has begun or Store history cannot be read.
    pub async fn host_conversation_turn_after_store_idle(
        &self,
        command_id: CommandId,
    ) -> Result<Option<HostConversationTurn>, RuntimeError> {
        self.wait_for_store_calls().await;
        let history = self.host_conversation_history().await?;
        Ok(history
            .into_iter()
            .find(|turn| turn.command_id == command_id))
    }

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
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<ShutdownReport, RuntimeError> {
        {
            let _admission = self
                .inner
                .admission_gate
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            self.inner.shutting_down.store(true, Ordering::Release);
        }
        #[cfg(target_os = "macos")]
        self.inner.voice.cancel_active().await;
        self.stop_routine_scheduler().await?;
        let mut cancelled = 0;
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
                    cancelled += 1;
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
        let still_running = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .len();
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
        Ok(ShutdownReport {
            cancelled,
            still_running,
        })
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

    pub(super) async fn cancel(
        &self,
        command_id: CommandId,
        run: RunId,
    ) -> Result<CommandReceipt, RuntimeError> {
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
            let receipt = initial_active
                .cancellation_receipt
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .clone()
                .ok_or(RuntimeError::StoreWorkerFailed)?;
            drop(finalization_guard);
            wait_for_provider_stop(&initial_active).await;
            #[cfg(test)]
            self.hold_test_gate(&self.inner.cancel_after_provider_stop_hook)
                .await;
            return Ok(receipt);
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
        let result = self
            .cancel_persisted_with_id(command_id, run, &active)
            .await;
        drop(finalization_guard);
        let receipt = result?;
        wait_for_provider_stop(&active).await;
        #[cfg(test)]
        self.hold_test_gate(&self.inner.cancel_after_provider_stop_hook)
            .await;
        Ok(receipt)
    }

    #[cfg(test)]
    pub(super) async fn hold_test_gate(&self, hook: &Mutex<Option<RuntimeTestGate>>) {
        let hook = hook.lock().ok().and_then(|mut hook| hook.take());
        if let Some((reached, release)) = hook {
            let _ = reached.send(());
            let _ = release.await;
        }
    }

    async fn cancel_persisted(&self, run: RunId, active: &ActiveRun) -> Result<(), RuntimeError> {
        self.cancel_persisted_with_id(CommandId::new(), run, active)
            .await
            .map(|_| ())
    }

    async fn cancel_persisted_with_id(
        &self,
        command_id: CommandId,
        run: RunId,
        active: &ActiveRun,
    ) -> Result<CommandReceipt, RuntimeError> {
        let fence = active.fence;
        let attempt = active.attempt;
        let receipt = self
            .store_call(move |store| {
                if let Some(attempt) = attempt {
                    store.cancel_run_attempt(command_id, run, attempt, fence)
                } else {
                    store.transition_run(command_id, run, RunState::Cancelled, fence)
                }
            })
            .await?;
        *active
            .cancellation_receipt
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)? = Some(receipt.clone());
        active.cancellation_committed.store(true, Ordering::Release);
        active.terminal_persisted.store(true, Ordering::Release);
        active.cancellation.cancel();
        Ok(receipt)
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
        self.inner.store_workers.wait_for_idle().await;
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
