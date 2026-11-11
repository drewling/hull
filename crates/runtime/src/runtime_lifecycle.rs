//! Runtime admission, cancellation, and shutdown lifecycle.

use super::{
    CommandId, HostConversationTurn, RunId, Runtime, RuntimeError, ShutdownMode, close_mcp_sessions,
};
use std::sync::atomic::Ordering;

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
        self.wait_for_store_calls().await?;
        let history = self.host_conversation_history().await?;
        Ok(history
            .into_iter()
            .find(|turn| turn.command_id == command_id))
    }

    /// Stops new work, cancels or drains active generations, joins tracked tasks and Store calls,
    /// then closes Runtime-owned MCP sessions.
    ///
    /// After success, Runtime has joined its tracked tasks and released its Store handle.
    /// The coordinator may be reopened while Runtime clones still exist, provided the caller has
    /// dropped any separately held Store clone.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if cancellation persistence or active-run
    /// bookkeeping fails, or an MCP shutdown error if a session cannot close.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<(), RuntimeError> {
        let cancelling = {
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            self.inner.shutting_down.store(true, Ordering::Release);
            if mode == ShutdownMode::CancelActive {
                active.values().cloned().collect::<Vec<_>>()
            } else {
                Vec::new()
            }
        };
        self.stop_routine_scheduler().await?;
        for active in &cancelling {
            active.cancellation.cancel();
        }
        self.inner.tasks.close();
        self.inner.tasks.wait().await;
        self.inner.blocking_completions.close_admission()?;
        self.inner.tasks.wait().await;
        loop {
            let changed = self.inner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .is_empty()
            {
                break;
            }
            changed.await;
        }
        self.wait_for_store_calls().await?;
        self.inner.shell_tasks.shutdown().await;
        self.close_host_mcp_sessions().await?;
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take();
        drop(store);
        if cancelling
            .iter()
            .any(|active| !active.done.cancellation_persisted.load(Ordering::Acquire))
        {
            return Err(RuntimeError::StoreWorkerFailed);
        }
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

    /// Cancels an active run and waits for its finalization.
    ///
    /// # Errors
    /// Returns an error if the run is not active or cancellation could not be saved.
    pub async fn cancel(&self, _command_id: CommandId, run: RunId) -> Result<(), RuntimeError> {
        let active = {
            let active_runs = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            active_runs
                .get(&run)
                .cloned()
                .ok_or(RuntimeError::RunNotActive)?
        };
        active.cancellation.cancel();
        active.done.wait().await;
        if !active.done.cancellation_persisted.load(Ordering::Acquire) {
            return Err(RuntimeError::StoreWorkerFailed);
        }
        self.inner.routine_scheduler_changed.notify_one();
        Ok(())
    }

    async fn wait_for_store_calls(&self) -> Result<(), RuntimeError> {
        self.inner.blocking_completions.drain().await
    }
}
