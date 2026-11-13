use crate::{ActiveRun, Runtime, RuntimeError};
use hull_core::TaskState;
use hull_core::{ArtifactRef, AttemptId, CommandId, ProjectId, RunId, RunState, SeatId, TaskId};

pub(super) struct TerminalStateInput {
    pub(super) run: RunId,
    pub(super) project: Option<ProjectId>,
    pub(super) owner: SeatId,
    pub(super) transition: TerminalTransition,
}

pub(super) enum TerminalTransition {
    CancellationAlreadyCommitted,
    Finish {
        state: RunState,
        error: Option<String>,
    },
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
    active_run: &ActiveRun,
) -> Option<RuntimeError> {
    let TerminalTransition::Finish { state, error } = input.transition else {
        return None;
    };
    let changes = runtime.inner.changes.clone();
    runtime
        .store_call(move |store| {
            store.finish_run(input.run, state, input.owner, error.as_deref())?;
            drop(changes.send(crate::RuntimeChange::Run(crate::RunChange {
                project: input.project,
                owner: input.owner,
                run: input.run,
                state: None,
            })));
            Ok(())
        })
        .await
        .map(|_| {
            active_run
                .terminal_persisted
                .store(true, std::sync::atomic::Ordering::Release);
        })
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
    let snapshot = match runtime
        .store_call(move |store| store.work_snapshot(project, task, 500))
        .await
    {
        Ok(snapshot) => snapshot,
        Err(RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if snapshot.task != task
        || snapshot.scope.project() != project
        || snapshot.cancellation.is_some()
        || snapshot.owner != owner
        || snapshot.state != TaskState::Pending
        || snapshot.blocked_reason.is_some()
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
    let snapshot = match runtime
        .store_call(move |store| store.work_snapshot(project, task, 500))
        .await
    {
        Ok(snapshot) => snapshot,
        Err(RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => return Ok(()),
        Err(error) => return Err(error),
    };
    if snapshot.task != task
        || snapshot.scope.project() != project
        || snapshot.cancellation.is_some()
        || snapshot.owner != owner
        || snapshot.state != TaskState::Pending
        || snapshot.blocked_reason.is_some()
    {
        return Ok(());
    }
    if snapshot.state == TaskState::Completed {
        return Ok(());
    }

    runtime
        .complete_work_with_evidence_inner(CommandId::new(), project, task, owner, vec![evidence])
        .await?;
    Ok(())
}
