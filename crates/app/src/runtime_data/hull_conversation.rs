use super::bootstrap::{ReadGuard, ReadTracker};
use hull_runtime::{
    CommandId, HostConversationDraft, HostConversationStreamEvent, HostConversationSubmission,
    HostConversationTurn, HostConversationTurnRecovery, Runtime, RuntimeError,
};
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// App-facing bridge for Hull's host-only conversation. It deliberately has no project argument.
#[derive(Clone)]
pub(crate) struct HullConversationController {
    runtime: Runtime,
    executor: Handle,
    tracker: Option<Arc<ReadTracker>>,
}

impl HullConversationController {
    #[cfg(test)]
    pub(crate) fn new(runtime: Runtime, executor: Handle) -> Self {
        Self {
            runtime,
            executor,
            tracker: None,
        }
    }

    pub(super) fn from_host(runtime: Runtime, executor: Handle, tracker: Arc<ReadTracker>) -> Self {
        Self {
            runtime,
            executor,
            tracker: Some(tracker),
        }
    }

    fn admit(&self) -> Result<Option<ReadGuard>, RuntimeError> {
        self.tracker
            .as_ref()
            .map(|tracker| tracker.begin_operation().ok_or(RuntimeError::ShuttingDown))
            .transpose()
    }

    pub(crate) async fn load(&self) -> Result<Vec<HostConversationTurn>, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self.admit()?;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.host_conversation_history().await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn load_turn_after_store_idle(
        &self,
        command_id: CommandId,
    ) -> Result<Option<HostConversationTurn>, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self.admit()?;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .host_conversation_turn_after_store_idle(command_id)
                    .await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn record_unadmitted_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: String,
        failure: String,
    ) -> Result<HostConversationTurnRecovery, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self.admit()?;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .record_unadmitted_host_conversation_turn(command_id, user_text, failure)
                    .await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn load_draft(&self) -> Result<HostConversationDraft, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self.admit()?;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.host_conversation_draft().await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) fn save_draft(
        &self,
        revision: u64,
        text: String,
    ) -> impl std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static {
        let runtime = self.runtime.clone();
        let guard = self.admit();
        let task = self.executor.spawn(async move {
            let _guard = guard?;
            runtime.save_host_conversation_draft(revision, text).await
        });
        async move { task.await.map_err(|_| RuntimeError::StoreWorkerFailed)? }
    }

    /// Recovers interrupted turns before the first view history load. Navigation never calls this.
    pub(crate) async fn recover_after_restart(&self) -> Result<usize, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self.admit()?;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.recover_host_conversation_after_restart().await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn send(
        &self,
        command_id: CommandId,
        text: String,
        cancellation: CancellationToken,
    ) -> Result<HostConversationSubmission, RuntimeError> {
        let runtime = self.runtime.clone();
        let guard = self
            .tracker
            .as_ref()
            .map(|tracker| {
                tracker
                    .begin_cancellable_operation(cancellation.clone())
                    .ok_or(RuntimeError::ShuttingDown)
            })
            .transpose()?;
        self.executor
            .spawn(async move {
                let _guard: Option<ReadGuard> = guard;
                runtime
                    .send_host_conversation_message(command_id, text, cancellation)
                    .await
            })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) fn subscribe(
        &self,
    ) -> tokio::sync::broadcast::Receiver<HostConversationStreamEvent> {
        self.runtime.subscribe_host_conversation()
    }
}
