use crate::{ActiveRun, Runtime, RuntimeError};
use hull_core::{ArtifactRef, AttemptId, CommandId, ProjectId, RunId, RunState, SeatId, TaskId};
use hull_store::QueueItemState;

pub(super) struct TerminalStateInput {
    pub(super) run: RunId,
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
    let RuntimeError::Provider(error) = error? else {
        return None;
    };
    Some(
        error
            .to_string()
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
    runtime
        .store_call(move |store| {
            store.finish_run(
                CommandId::new(),
                input.run,
                state,
                input.owner,
                error.as_deref(),
            )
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
) -> Result<Option<hull_core::QueueItemId>, RuntimeError> {
    let snapshot = match runtime.work_snapshot(project, task, 500).await {
        Ok(snapshot) => snapshot,
        Err(RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if snapshot.task != task
        || snapshot.scope.project() != project
        || snapshot.cancellation.is_some()
        || snapshot.obligations.len() != 1
    {
        return Ok(None);
    }
    let Some(obligation) = snapshot.obligations.first() else {
        return Ok(None);
    };
    if obligation.state != QueueItemState::Pending
        || obligation.owner != owner
        || obligation.blocked_reason.is_some()
    {
        return Ok(None);
    }

    let source_item = match runtime
        .store_call(move |store| store.run_source_obligation(run, attempt, owner))
        .await
    {
        Ok(item) => item,
        Err(RuntimeError::Store(hull_store::StoreError::WrongOwner)) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(source_item.filter(|item| *item == obligation.id))
}

pub(super) async fn complete_source_work(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    item: hull_core::QueueItemId,
    owner: SeatId,
    evidence: ArtifactRef,
) -> Result<(), RuntimeError> {
    let snapshot = match runtime.work_snapshot(project, task, 500).await {
        Ok(snapshot) => snapshot,
        Err(RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => return Ok(()),
        Err(error) => return Err(error),
    };
    if snapshot.task != task
        || snapshot.scope.project() != project
        || snapshot.cancellation.is_some()
        || snapshot.obligations.len() != 1
    {
        return Ok(());
    }
    let Some(obligation) = snapshot.obligations.iter().find(|entry| entry.id == item) else {
        return Ok(());
    };
    if obligation.state == QueueItemState::Completed {
        return Ok(());
    }
    if obligation.state != QueueItemState::Pending
        || obligation.owner != owner
        || obligation.blocked_reason.is_some()
    {
        return Ok(());
    }

    runtime
        .complete_work_with_evidence_inner(
            CommandId::new(),
            project,
            task,
            item,
            snapshot.revision,
            owner,
            vec![evidence],
        )
        .await?;
    Ok(())
}
