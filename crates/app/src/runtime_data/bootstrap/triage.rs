//! Local-user access to the current Away triage attempt.
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData};
use hull_core::{AwayTriageRetry, DecisionId, MessageId, ProjectId};
use hull_runtime::DecisionReadContext;

impl RuntimeHostData {
    /// Asks Hull to review the selected question again.
    pub(crate) async fn retry_away_triage(
        &self,
        projects: Vec<ProjectId>,
        project: Option<ProjectId>,
        decision: DecisionId,
        retry: AwayTriageRetry,
    ) -> Result<MessageId, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = if project.is_none() {
                    DecisionReadContext::for_local_user_including_host(projects)
                } else {
                    DecisionReadContext::for_local_user(projects)?
                };
                runtime
                    .retry_away_triage(&context, project, decision, retry)
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
}
