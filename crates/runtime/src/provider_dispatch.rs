use crate::{Runtime, RuntimeError};
use hull_core::{AttemptId, Message, ProjectId, RunId, SeatId, TaskId};
use hull_store::CompletedOutcomeLandingInput;

#[derive(Clone)]
pub(super) enum ProviderDispatchContext {
    Store {
        project: ProjectId,
        owner: SeatId,
        completed_landing: Option<u64>,
    },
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
    let (project, owner, completed_landing) = match context {
        ProviderDispatchContext::Store {
            project,
            owner,
            completed_landing,
        } => (project, owner, completed_landing),
        #[cfg(test)]
        ProviderDispatchContext::TestBypass => return Ok(messages),
    };

    let nudge = if include_plan {
        runtime
            .unfinished_todo_nudge(*project, *owner)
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

    if let Some(outcome_revision) = completed_landing {
        let input = CompletedOutcomeLandingInput {
            run,
            attempt,
            owner: *owner,
            outcome_revision: *outcome_revision,
        };
        runtime
            .store_call(move |store| store.validate_completed_outcome_landing(&input))
            .await?;
    }

    Ok(messages)
}

pub(super) fn is_pre_dispatch_failure(error: &RuntimeError) -> bool {
    matches!(error, RuntimeError::SavedPlanRefreshFailed(_))
}
