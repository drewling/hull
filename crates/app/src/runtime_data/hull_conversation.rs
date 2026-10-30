use hull_runtime::{
    CommandId, HostConversationDraft, HostConversationStreamEvent, HostConversationSubmission,
    HostConversationTurn, Runtime, RuntimeError,
};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// App-facing bridge for Hull's host-only conversation. It deliberately has no project argument.
#[derive(Clone)]
pub(crate) struct HullConversationController {
    runtime: Runtime,
    executor: Handle,
}

impl HullConversationController {
    pub(crate) fn new(runtime: Runtime, executor: Handle) -> Self {
        Self { runtime, executor }
    }

    pub(crate) async fn load(&self) -> Result<Vec<HostConversationTurn>, RuntimeError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.host_conversation_history().await })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) async fn load_draft(&self) -> Result<HostConversationDraft, RuntimeError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.host_conversation_draft().await })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(crate) fn save_draft(
        &self,
        revision: u64,
        text: String,
    ) -> impl std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static {
        let runtime = self.runtime.clone();
        let task = self
            .executor
            .spawn(async move { runtime.save_host_conversation_draft(revision, text).await });
        async move { task.await.map_err(|_| RuntimeError::StoreWorkerFailed)? }
    }

    /// Recovers interrupted turns before the first view history load. Navigation never calls this.
    pub(crate) async fn recover_after_restart(&self) -> Result<usize, RuntimeError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.recover_host_conversation_after_restart().await })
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
        self.executor
            .spawn(async move {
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
