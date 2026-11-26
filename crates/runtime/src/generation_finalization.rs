use crate::{Runtime, RuntimeError};
use hull_core::{ArtifactRef, AttemptId, ProjectId, RunId, RunState, SeatId, TaskId};

pub(super) struct TerminalStateInput {
    pub(super) run: RunId,
    pub(super) project: Option<ProjectId>,
    pub(super) owner: SeatId,
    pub(super) state: RunState,
    pub(super) error: Option<String>,
}

const MAX_ATTEMPT_FAILURE_DETAIL_CHARS: usize = 1_024;

// This persisted text comes from ProviderError::Display, which must stay free of credentials,
// request or response bodies, and secret-bearing URLs.
pub(super) fn provider_failure_detail(error: Option<&RuntimeError>) -> Option<String> {
    let message = match error? {
        RuntimeError::Provider(error) => error.to_string(),
        RuntimeError::ProjectRootChanged => RuntimeError::ProjectRootChanged.to_string(),
        _ => return None,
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
    input: TerminalStateInput,
) -> Option<RuntimeError> {
    let changes = runtime.inner.changes.clone();
    runtime
        .store_call(move |store| {
            store.finish_run(input.run, input.state, input.owner, input.error.as_deref())?;
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project: input.project,
                owner: input.owner,
                run: input.run,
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
        Err(RuntimeError::Store(hull_store::StoreError::WrongOwner)) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(source_task.filter(|source_task| *source_task == task))
}

pub(super) async fn complete_source_work(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    evidence: ArtifactRef,
) -> Result<(), RuntimeError> {
    if !runtime
        .store_call(move |store| store.work_needs_completion(project, task, owner))
        .await?
    {
        return Ok(());
    }

    runtime
        .complete_work_with_evidence_inner(project, task, owner, vec![evidence])
        .await?;
    Ok(())
}
