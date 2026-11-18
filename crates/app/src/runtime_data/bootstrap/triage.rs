//! Local-user access to the current Away triage attempt.
use super::{ReadAdmission, RuntimeHostData};
use hull_core::{AwayTriageRetry, DecisionId, MessageId, ProjectId};
use hull_runtime::DecisionReadContext;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TriageRetryError {
    RefreshRequired,
    Unknown,
}

impl RuntimeHostData {
    /// Retrying an uncertain result must retain the identical command and expectation.
    pub(crate) async fn retry_away_triage(
        &self,
        projects: Vec<ProjectId>,
        project: Option<ProjectId>,
        decision: DecisionId,
        retry: AwayTriageRetry,
    ) -> Result<MessageId, TriageRetryError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy | ReadAdmission::Closed => return Err(TriageRetryError::Unknown),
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
            .map_err(|_| TriageRetryError::Unknown)?
            .map_err(|error| {
                if error.triage_retry_needs_refresh() {
                    TriageRetryError::RefreshRequired
                } else {
                    TriageRetryError::Unknown
                }
            })
    }
}
