use super::{ReadGuard, RuntimeProjectData};
use hull_core::{VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceUpdate};
use hull_runtime::VoiceOperationError;
use std::{future::Future, pin::Pin};

#[derive(Debug)]
pub(crate) enum VoiceTaskError {
    ExecutorStopped,
    TaskFailed,
    Operation(VoiceOperationError),
}

impl RuntimeProjectData {
    pub(crate) async fn voice_model_assets_present(&self) -> Result<bool, VoiceTaskError> {
        let runtime = self.runtime.clone();
        self.run_voice_on_executor(Box::pin(async move {
            runtime
                .voice_model_assets_present()
                .await
                .map_err(VoiceTaskError::Operation)
        }))
        .await
    }

    pub(crate) async fn begin_voice_capture(
        &self,
        target: VoiceTarget,
        cancellation: VoiceCancellation,
    ) -> Result<VoiceSessionId, VoiceTaskError> {
        let runtime = self.runtime.clone();
        self.run_voice_on_executor(Box::pin(async move {
            runtime
                .begin_voice_capture(target, cancellation)
                .await
                .map_err(VoiceTaskError::Operation)
        }))
        .await
    }

    pub(crate) async fn stop_voice_capture(
        &self,
        session: VoiceSessionId,
    ) -> Result<VoiceUpdate, VoiceTaskError> {
        let runtime = self.runtime.clone();
        self.run_voice_on_executor(Box::pin(async move {
            runtime
                .stop_voice_capture(session)
                .await
                .map_err(VoiceTaskError::Operation)
        }))
        .await
    }

    pub(crate) async fn cancel_voice_capture(
        &self,
        session: VoiceSessionId,
    ) -> Result<(), VoiceTaskError> {
        let runtime = self.runtime.clone();
        self.run_voice_on_executor(Box::pin(async move {
            runtime
                .cancel_voice_capture(session)
                .await
                .map_err(VoiceTaskError::Operation)
        }))
        .await
    }

    async fn run_voice_on_executor<T>(
        &self,
        future: Pin<Box<dyn Future<Output = Result<T, VoiceTaskError>> + Send + 'static>>,
    ) -> Result<T, VoiceTaskError>
    where
        T: Send + 'static,
    {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(VoiceTaskError::ExecutorStopped)?;
        self.executor
            .spawn(async move {
                let _guard: ReadGuard = guard;
                future.await
            })
            .await
            .map_err(|_| VoiceTaskError::TaskFailed)?
    }
}
