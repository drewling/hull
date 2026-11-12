use super::{ProjectLoadError, RuntimeHostData, RuntimeProjectData, StartedRun};
use hull_core::{RunId, RunState};
use hull_runtime::{RunAdmitted, RuntimeError, ToolActivityPhase};
use tokio::sync::{broadcast, oneshot};

impl RuntimeProjectData {
    pub(crate) fn changes_since(
        &self,
        receiver: &mut broadcast::Receiver<hull_runtime::RuntimeChange>,
    ) -> Result<bool, ProjectLoadError> {
        loop {
            match receiver.try_recv() {
                Ok(hull_runtime::RuntimeChange::Run(change))
                    if change.project == Some(self.project()) =>
                {
                    return Ok(true);
                }
                Ok(hull_runtime::RuntimeChange::Data { project, .. })
                    if project.is_none_or(|project| project == self.project()) =>
                {
                    return Ok(true);
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Lagged(_)) => return Ok(true),
                Err(broadcast::error::TryRecvError::Empty) => return Ok(false),
                Err(broadcast::error::TryRecvError::Closed) => {
                    return Err(ProjectLoadError::ExecutorStopped);
                }
            }
        }
    }
}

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

    pub(crate) fn subscribe_run_streams(
        &self,
    ) -> (
        broadcast::Receiver<RunAdmitted>,
        broadcast::Receiver<hull_runtime::ProvisionalOutput>,
    ) {
        let provisional = self.runtime.subscribe_provisional();
        (self.runtime.subscribe_run_admitted(), provisional)
    }

    pub(crate) fn observe_admitted_run(
        &self,
        admitted: RunAdmitted,
        provisional: broadcast::Receiver<hull_runtime::ProvisionalOutput>,
    ) -> Result<StartedRun, RuntimeError> {
        let mut activity = self.runtime.prepare_tool_activity(admitted.run)?;
        let mut changed = activity.receiver_mut().clone();
        let runtime = self.runtime.clone();
        let (sender, completion) = oneshot::channel();
        self.executor.spawn(async move {
            let result = async {
                loop {
                    let record = runtime.run_record(admitted.project, admitted.run).await?;
                    match record.map(|record| record.state) {
                        Some(RunState::Running) => {}
                        Some(state) => return Ok(state),
                        None => return Err(RuntimeError::StoreWorkerFailed),
                    }
                    if changed.borrow_and_update().phase == ToolActivityPhase::Finished {
                        // The finish guard follows the durable terminal write; reread its outcome.
                        let record = runtime.run_record(admitted.project, admitted.run).await?;
                        return match record.map(|record| record.state) {
                            Some(state) if state != RunState::Running => Ok(state),
                            _ => Err(RuntimeError::StoreWorkerFailed),
                        };
                    }
                    changed
                        .changed()
                        .await
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                }
            }
            .await;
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
            provisional,
            completion,
        })
    }
}
