use crate::{Runtime, RuntimeError};
use hull_core::{AttemptId, CommandId, Message, OwnerFence, ProjectId, RunId, SeatId, TaskId};
use hull_store::{
    BlockInterruptedRunInput, BlockedRunResumeStatus, CompletedOutcomeLandingInput,
    ProjectOperationRef,
};

#[derive(Clone, Copy)]
pub(super) enum DispatchCertainty {
    Track,
    CompletedManualCompaction,
    CompletedWorkLanding {
        completion_command_id: CommandId,
        outcome_revision: u64,
    },
}

#[derive(Clone)]
pub(super) enum ProviderDispatchContext {
    Store {
        project: ProjectId,
        seat: SeatId,
        fence: OwnerFence,
        operation: ProjectOperationRef,
        certainty: DispatchCertainty,
    },
    #[cfg(test)]
    TestBypass,
}

pub(super) async fn completed_work_outcome_revision(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    seat: SeatId,
) -> Result<Option<u64>, RuntimeError> {
    let snapshot = runtime
        .store_call(move |store| store.work_snapshot(project, task, 16))
        .await?;
    Ok(snapshot
        .completion
        .filter(|completion| {
            completion.current
                && completion.source_run == run
                && completion.source_attempt == attempt
                && completion.actor == hull_core::Actor::Seat(seat)
        })
        .map(|completion| completion.revision))
}

pub(super) async fn prepare_dispatch(
    runtime: &Runtime,
    run: RunId,
    attempt: hull_core::AttemptId,
    messages: Vec<Message>,
    context: &ProviderDispatchContext,
    include_plan: bool,
) -> Result<Vec<Message>, RuntimeError> {
    let (project, seat, fence, operation, certainty) = match context {
        ProviderDispatchContext::Store {
            project,
            seat,
            fence,
            operation,
            certainty,
        } => (project, seat, fence, operation, certainty),
        #[cfg(test)]
        ProviderDispatchContext::TestBypass => return Ok(messages),
    };

    let nudge = if include_plan {
        runtime
            .unfinished_todo_nudge(*project, *seat)
            .await
            .map_err(|error| RuntimeError::SavedPlanRefreshFailed(Box::new(error)))?
    } else {
        None
    };
    let mut messages = messages;
    if include_plan {
        if let Some(nudge) = nudge {
            messages.retain(|message| !crate::todo_nudge::is_saved_plan_nudge(message));
            messages.push(nudge);
        }
    } else {
        messages.retain(|message| !crate::todo_nudge::is_saved_plan_nudge(message));
    }

    if matches!(certainty, DispatchCertainty::Track) {
        let command_id = CommandId::new();
        let fence = *fence;
        let operation = operation.clone();
        runtime
            .store_call(move |store| {
                store.mark_provider_dispatch_possible(command_id, run, attempt, fence, &operation)
            })
            .await
            .map_err(|error| RuntimeError::DispatchCertaintyPersistFailed(Box::new(error)))?;
    } else if let DispatchCertainty::CompletedWorkLanding {
        completion_command_id,
        outcome_revision,
    } = certainty
    {
        let input = CompletedOutcomeLandingInput {
            command_id: CommandId::new(),
            run,
            attempt,
            fence: *fence,
            completion_command_id: *completion_command_id,
            outcome_revision: *outcome_revision,
        };
        let operation = operation.clone();
        let admission = runtime
            .store_call(move |store| store.admit_completed_outcome_landing(&input, &operation))
            .await?;
        if !admission.newly_admitted {
            return Err(RuntimeError::Store(hull_store::StoreError::WrongOwner));
        }
    }

    Ok(messages)
}

pub(super) fn is_pre_dispatch_failure(error: &RuntimeError) -> bool {
    matches!(
        error,
        RuntimeError::SavedPlanRefreshFailed(_) | RuntimeError::DispatchCertaintyPersistFailed(_)
    )
}

pub(super) async fn block_interrupted_run(
    runtime: &Runtime,
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
    operation: &ProjectOperationRef,
) -> Result<(), RuntimeError> {
    let (transcript_records, transcript_snapshot) = runtime
        .store_call(move |store| store.context_transcripts_with_snapshot(run))
        .await?;
    runtime
        .load_transcript_records(transcript_records.clone())
        .await?;

    let input = BlockInterruptedRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        fence,
        transcript_records,
        transcript_snapshot,
    };
    let operation = operation.clone();
    runtime
        .store_call(move |store| store.block_interrupted_run(&input, &operation))
        .await?;
    Ok(())
}

impl Runtime {
    /// Reads the advisory safe-continuation status for a durably blocked run.
    /// Store rechecks eligibility atomically when an explicit continuation is admitted.
    ///
    /// # Errors
    /// Returns an error if the runtime is shutting down or Store cannot read the run status.
    pub async fn blocked_run_resume_status(
        &self,
        run: RunId,
    ) -> Result<Option<BlockedRunResumeStatus>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.blocked_run_resume_status(run))
            .await
    }
}
