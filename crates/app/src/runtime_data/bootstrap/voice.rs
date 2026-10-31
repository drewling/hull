use super::{ReadGuard, RuntimeProjectData};
use hull_core::{VoiceCancellation, VoiceSessionId, VoiceTarget, VoiceUpdate};
use hull_runtime::VoiceOperationError;
use std::{future::Future, pin::Pin};

#[derive(Debug)]
pub(crate) enum VoiceTaskError {
    SimulatedPreview,
    ExecutorStopped,
    TaskFailed,
    Operation(VoiceOperationError),
}

impl VoiceTaskError {
    pub(crate) fn is_simulated_preview(&self) -> bool {
        matches!(self, Self::SimulatedPreview)
    }
}

impl RuntimeProjectData {
    pub(crate) async fn voice_model_assets_present(&self) -> Result<bool, VoiceTaskError> {
        let runtime = self.runtime.clone();
        self.run_voice_on_executor(Box::pin(async move {
            runtime
                .voice_model_assets_present()
                .map_err(VoiceTaskError::Operation)
        }))
        .await
    }

    pub(crate) async fn begin_voice_capture(
        &self,
        target: VoiceTarget,
        cancellation: VoiceCancellation,
        simulated_preview: bool,
    ) -> Result<VoiceSessionId, VoiceTaskError> {
        ensure_live_capture(simulated_preview)?;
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

fn ensure_live_capture(simulated_preview: bool) -> Result<(), VoiceTaskError> {
    if simulated_preview {
        Err(VoiceTaskError::SimulatedPreview)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{VoiceTaskError, ensure_live_capture};

    #[test]
    fn simulated_preview_rejects_capture_before_runtime_dispatch() {
        assert!(matches!(
            ensure_live_capture(true),
            Err(VoiceTaskError::SimulatedPreview)
        ));
        assert!(ensure_live_capture(false).is_ok());
    }
}
