use crate::runtime_error::RuntimeStoreFailure;
use crate::{Runtime, RuntimeError};
use hull_core::{ArtifactRef, AttemptId, ProjectId, RunContext, RunId, RunState, SeatId, TaskId};

const MAX_ATTEMPT_FAILURE_DETAIL_CHARS: usize = 1_024;

/// The stored reason a run failed, shown after reopening and relayed to the requester. Messages
/// are fixed or come from `ProviderError::Display`, which stays free of credentials and bodies;
/// errors that carry hook output, paths or I/O text are replaced by a fixed sentence.
pub(super) fn failure_detail(error: Option<&RuntimeError>) -> Option<String> {
    let message = match error? {
        RuntimeError::Provider(error) => error.to_string(),
        RuntimeError::Store(_) => "Hull couldn't update its saved data. Try again, and restart Hull if it keeps failing.".to_owned(),
        RuntimeError::PromptBlocked(_) => "A configured hook blocked this prompt, so the model was not called. Change the prompt or the hook, then try again.".to_owned(),
        RuntimeError::HookFailed(_) => "A configured hook failed, so the run stopped. Fix or disable the hook, then try again.".to_owned(),
        RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_) => "Hull couldn't save the run's output to disk. Check free disk space and the Hull data folder, then try again.".to_owned(),
        RuntimeError::UserFileRead(_)
        | RuntimeError::PromptInstructionSourceLimit(_)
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
    completing: Option<(TaskId, ArtifactRef)>,
) -> Option<RuntimeError> {
    let run = context.run;
    let owner = context.owner;
    let project = context.project();
    let changes = runtime.inner.changes.clone();
    runtime
        .store_call(move |store| {
            match &completing {
                Some((task, evidence)) if state == RunState::Completed => {
                    store.finish_run_completing_work(
                        run,
                        owner,
                        *task,
                        std::slice::from_ref(evidence),
                    )?;
                }
                _ => store.finish_run(run, state, owner, error.as_deref())?,
            }
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project,
                owner,
                run,
                state: None,
            })));
            Ok(())
        })
        .await
        .err()
}

pub(super) async fn source_work_to_complete(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
) -> Result<Option<hull_core::TaskId>, RuntimeError> {
    if !runtime
        .store_call(move |store| store.work_needs_completion(project, task, owner))
        .await?
    {
        return Ok(None);
    }
    let source_task = match runtime
        .store_call(move |store| store.run_source_task(run, attempt, owner))
        .await
    {
        Ok(item) => item,
        Err(RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Work(
            hull_store::WorkErrorKind::WrongOwner,
        )))) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(source_task.filter(|source_task| *source_task == task))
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
    if source_work_to_complete(runtime, project, task, run, attempt, owner)
        .await?
        .is_none()
    {
        return Ok(None);
    }
    runtime
        .store_call(move |store| {
            if store.reply_needs_no_answer(run, task, owner)? {
                return Ok(None);
            }
            let mut waiting = Vec::new();
            for (_, requester, _) in store.open_requests(run, owner)? {
                if let Some((name, _)) = store.seat_label(requester)?
                    && !waiting.contains(&name)
                {
                    waiting.push(name);
                }
            }
            let waiting = match waiting.as_slice() {
                [] => "someone is".to_owned(),
                [name] => format!("{name} is"),
                names => format!("{} are", names.join(" and ")),
            };
            Ok(Some(format!(
                "Your last response was empty, and {waiting} still waiting for your answer. Reply now with the result, or with what is done and what you are still waiting for. An empty reply ends this work as failed.",
            )))
        })
        .await
}

#[cfg(test)]
mod tests;
