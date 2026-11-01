//! Read-only seat prompt previews through the shared Runtime read lifecycle.

use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::SeatId;
use hull_runtime::{PromptContextOptions, PromptContextSnapshot};

impl RuntimeProjectData {
    pub(crate) async fn load_prompt_context(
        &self,
        seat: SeatId,
    ) -> Result<PromptContextSnapshot, ProjectLoadError> {
        let guard = loop {
            match self.tracker.begin() {
                ReadAdmission::Acquired(guard) => break guard,
                ReadAdmission::Busy => {
                    if !self.tracker.wait_for_capacity().await {
                        return Err(ProjectLoadError::ExecutorStopped);
                    }
                }
                ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .prompt_context(project, seat, PromptContextOptions::default())
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }
}
