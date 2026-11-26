//! Runtime admission, cancellation, and shutdown lifecycle.

use super::{RunId, RunState, Runtime, RuntimeError, ShutdownMode, close_mcp_sessions};
use std::sync::PoisonError;
use tokio_util::task::task_tracker::TaskTrackerToken;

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
            if mode == ShutdownMode::CancelActive {
                let active = self
                    .inner
                    .active
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .iter()
                    .map(|(id, run)| (*id, run.clone()))
                    .collect::<Vec<_>>();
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
                        self.inner.store_workers.wait().await;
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
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take();
        self.inner.store_workers.wait().await;
        self.inner.shell_tasks.shutdown().await;
        self.close_host_mcp_sessions().await?;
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
        self.inner.store_workers.wait().await;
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

    /// Waits for the durable outcome of an externally admitted run using its activity watch.
    ///
    /// # Errors
    /// Returns an error if the run cannot be read or its activity watch closes before completion.
    pub async fn wait_for_observed_run(
        &self,
        admitted: crate::RunAdmitted,
        mut changed: tokio::sync::watch::Receiver<crate::ToolActivitySnapshot>,
    ) -> Result<RunState, RuntimeError> {
        loop {
            let record = self.run_record(admitted.project, admitted.run).await?;
            match record.map(|record| record.state) {
                Some(RunState::Running) => {}
                Some(state) => return Ok(state),
                None => return Err(RuntimeError::StoreWorkerFailed),
            }
            if changed.borrow_and_update().phase == crate::ToolActivityPhase::Finished {
                let record = self.run_record(admitted.project, admitted.run).await?;
                return match record.map(|record| record.state) {
                    Some(state) if state != RunState::Running => Ok(state),
                    _ => Err(RuntimeError::StoreWorkerFailed),
                };
            }
            changed
                .changed()
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        }
    }

    pub(super) fn begin_public_operation(&self) -> Result<TaskTrackerToken, RuntimeError> {
        let shutting_down = self
            .inner
            .shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *shutting_down {
            return Err(RuntimeError::ShuttingDown);
        }
        Ok(self.inner.operations.token())
    }
}
