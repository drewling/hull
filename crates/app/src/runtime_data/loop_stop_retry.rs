//! Explicit loop-stop retry transport. A retry never answers the decision.
use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, DecisionId, ProjectId, RunId};
use hull_runtime::{
    CommitReceipt, DecisionReadContext, InterruptedRunDecisionLink, RetryStoppedDecision,
    RuntimeCommand,
};

impl RuntimeProjectData {
    pub async fn cancel_run(&self, command: CommandId, run: RunId) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .submit(RuntimeCommand::Cancel {
                        command_id: command,
                        run,
                    })
                    .await
                    .map(|_| ())
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn load_loop_stop_retry(
        &self,
        projects: Vec<ProjectId>,
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<Option<InterruptedRunDecisionLink>, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(projects)?;
                if runtime
                    .get_decision(&context, project, decision)
                    .await?
                    .is_none()
                {
                    return Ok(None);
                }
                runtime
                    .interrupted_run_for_decision(project, decision)
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Preserve the full request after an uncertain outcome. Dropping the waiter does not cancel
    /// the Runtime task, and a receipt is admission evidence, not a decision answer or success.
    pub async fn retry_loop_stop(
        &self,
        request: RetryStoppedDecision,
    ) -> Result<CommitReceipt, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.retry_stopped_decision(request).await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
}
