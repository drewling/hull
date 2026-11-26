use super::{ProjectLoadError, RunProvisionalReceiver, RuntimeHostData, StartedRun};
use hull_core::RunId;
use hull_runtime::{RunAdmitted, RuntimeError};
use tokio::sync::{broadcast, oneshot};

impl RuntimeHostData {
    pub async fn cancel_run(&self, run: RunId) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.cancel(run).await })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub(crate) fn subscribe_changes(&self) -> broadcast::Receiver<hull_runtime::RuntimeChange> {
        self.runtime.subscribe_changes()
    }

    pub(crate) fn subscribe_run_admissions(&self) -> broadcast::Receiver<RunAdmitted> {
        self.runtime.subscribe_run_admitted()
    }

    pub(crate) fn observe_admitted_run(
        &self,
        admitted: RunAdmitted,
    ) -> Result<StartedRun, RuntimeError> {
        let mut activity = self.runtime.prepare_tool_activity(admitted.run)?;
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
