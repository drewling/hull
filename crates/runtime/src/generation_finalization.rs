use crate::{Runtime, RuntimeError};
use hull_core::{ArtifactRef, AttemptId, ProjectId, RunContext, RunId, RunState, SeatId, TaskId};
use hull_store::RunWorkCompletion;

pub(super) enum Outcome {
    Completed,
    WaitingForReply,
    WaitingForUser,
    Cancelled,
    Interrupted,
    Failed(RuntimeError),
}

impl Outcome {
    pub(super) fn state(&self) -> RunState {
        match self {
            Self::Completed | Self::WaitingForReply | Self::WaitingForUser => RunState::Completed,
            Self::Cancelled => RunState::Cancelled,
            Self::Interrupted => RunState::Interrupted,
            Self::Failed(_) => RunState::Failed,
        }
    }

    /// Stop or Quit ended the turn, which keeps what it had said so far.
    pub(super) fn was_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Interrupted)
    }

    pub(super) fn failure_detail(&self) -> Option<String> {
        match self {
            Self::Failed(error) => failure_detail(Some(error)),
            _ => None,
        }
    }

    pub(super) fn into_result(self) -> Result<(), RuntimeError> {
        match self {
            Self::Failed(error) => Err(error),
            Self::Cancelled | Self::Interrupted => {
                Err(RuntimeError::Provider(crate::ProviderError::Cancelled))
            }
            _ => Ok(()),
        }
    }
}

const MAX_ATTEMPT_FAILURE_DETAIL_CHARS: usize = 1_024;

/// The stored reason a run failed, shown after reopening and relayed to the requester. Messages
/// are fixed or come from `ProviderError::Display`, which stays free of credentials and bodies;
/// errors that carry hook output, paths or I/O text are replaced by a fixed sentence, except
/// instruction-size errors, whose paths tell the user which file to shorten.
pub(super) fn failure_detail(error: Option<&RuntimeError>) -> Option<String> {
    let message = match error? {
        RuntimeError::Provider(error) => error.response_reason(),
        RuntimeError::Store(_) => "Hull couldn't update its saved data. Try again, and restart Hull if it keeps failing.".to_owned(),
        RuntimeError::PromptBlocked(_) => "A configured hook blocked this prompt, so the model was not called. Change the prompt or the hook, then try again.".to_owned(),
        RuntimeError::HookFailed(_) => "A configured hook failed, so the run stopped. Fix or disable the hook, then try again.".to_owned(),
        RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_) => "Hull couldn't save the run's output to disk. Check free disk space and the Hull data folder, then try again.".to_owned(),
        RuntimeError::UserFileRead(_)
        | RuntimeError::PromptInstructionSourceNotFile(_)
        | RuntimeError::ContextSourceUnavailableCause(_) => "Hull couldn't read a file this run needed. Check that it still exists, then try again.".to_owned(),
        other => other.to_string(),
    };
    Some(
        message
            .chars()
            .take(MAX_ATTEMPT_FAILURE_DETAIL_CHARS)
            .collect(),
    )
}

pub(super) async fn persist_terminal_state(
    runtime: &Runtime,
    context: &RunContext,
    state: RunState,
    error: Option<String>,
    completing: Option<(
        TaskId,
        ArtifactRef,
        String,
        AttemptId,
        Option<hull_core::MessagePathContext>,
    )>,
) -> Result<Vec<hull_store::PendingMessage>, RuntimeError> {
    let run = context.run;
    let owner = context.owner;
    let project = context.project();
    let changes = runtime.inner.changes.clone();
    runtime
        .store_call(move |store| {
            let released = match &completing {
                Some((task, evidence, result, attempt, path_context))
                    if state == RunState::Completed =>
                {
                    store.finish_run_completing_work(
                        run,
                        owner,
                        *attempt,
                        *task,
                        result.clone(),
                        std::slice::from_ref(evidence),
                        path_context.clone(),
                    )?
                }
                _ => store.finish_run(run, state, owner, error.as_deref())?,
            };
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project,
                owner,
                run,
                state: None,
            })));
            Ok(released)
        })
        .await
}

/// What to tell a model that ended without an answer its work still needs, or `None` when a blank
/// ending is fine.
pub(super) async fn missing_answer(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
) -> Result<Option<String>, RuntimeError> {
    let unanswered = matches!(
        runtime
            .store_call(move |store| store.run_work_completion(project, task, run, attempt, owner))
            .await?,
        RunWorkCompletion::AnswerNeeded
    );
    if !unanswered {
        return Ok(None);
    }
    Ok(Some("Your last response was empty, and someone is still waiting for your answer. Reply now with the result, or with what is done and what you are still waiting for. An empty reply ends this work as failed.".to_owned()))
}

#[cfg(test)]
mod tests;
