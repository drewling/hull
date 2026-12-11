use super::{ProjectLoadError, RunProvisionalReceiver, RuntimeHostData, StartedRun};
use hull_core::{ProjectId, RunId};
use hull_runtime::{RunAdmitted, RuntimeError};
use tokio::sync::{broadcast, oneshot};

impl RuntimeHostData {
    pub(crate) async fn projects_with_running_seats(
        &self,
    ) -> Result<std::collections::BTreeSet<ProjectId>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.projects_with_running_seats().await })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn cancel_run(&self, run: RunId) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.cancel(run).await })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Stops every seat in a project and drops the messages waiting for them.
    pub async fn stop_project(
        &self,
        project: hull_core::ProjectId,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.stop_project(project).await })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Stops one project seat and drops the messages waiting for it.
    pub async fn stop_seat(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.stop_seat(project, seat).await })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub(crate) fn subscribe_changes(&self) -> broadcast::Receiver<hull_runtime::RuntimeChange> {
        self.runtime.subscribe_changes()
    }

    pub(crate) fn observe_admitted_run(
        &self,
        admitted: RunAdmitted,
    ) -> Result<StartedRun, RuntimeError> {
        let mut activity = self.runtime.prepare_tool_activity(admitted.run)?;
        activity.expect_skill_install_presenter();
        let provisional = self.runtime.observe_live_response(admitted.run)?;
        let changed = activity.receiver_mut().clone();
        let runtime = self.runtime.clone();
        let (sender, completion) = oneshot::channel();
        self.executor.spawn(async move {
            let result = runtime.wait_for_observed_run(admitted, changed).await;
            match result {
                Err(error) => {
                // A failed observation does not establish the run's outcome.
                tracing::warn!(%error, run = %admitted.run, "Could not confirm observed run outcome");
                }
                Ok(state) => {
                    // A dropped view no longer needs the completion.
                    drop(sender.send(Ok(state)));
                }
            }
        });
        Ok(StartedRun {
            project: admitted.project,
            task: admitted.task,
            owner: admitted.owner,
            run: admitted.run,
            attempt: admitted.attempt,
            tool_activity: Some(activity),
            provisional: RunProvisionalReceiver::Snapshot(provisional),
            completion,
        })
    }
}
