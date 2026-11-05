use crate::{ActiveRun, Runtime, RuntimeError};
use hull_core::{
    ArtifactRef, AttemptId, AttemptState, CommandId, OwnerFence, ProjectId, RunId, RunState, TaskId,
};
use hull_store::QueueItemState;

pub(super) struct TerminalStateInput {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) fence: OwnerFence,
    pub(super) transition: TerminalTransition,
}

pub(super) enum TerminalTransition {
    CancellationAlreadyCommitted,
    FallbackSettled(RunState),
    AttemptAndRun {
        attempt: AttemptState,
        run: RunState,
        failure_detail: Option<String>,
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
    let result = match input.transition {
        TerminalTransition::CancellationAlreadyCommitted => return None,
        TerminalTransition::FallbackSettled(state) => {
            runtime
                .store_call(move |store| {
                    store.transition_run(CommandId::new(), input.run, state, input.fence)
                })
                .await
        }
        TerminalTransition::AttemptAndRun {
            attempt,
            run,
            failure_detail,
        } => {
            if let Err(error) = runtime
                .store_call(move |store| {
                    if attempt == AttemptState::Failed
                        && let Some(detail) = failure_detail
                    {
                        return store.fail_attempt_with_detail(
                            CommandId::new(),
                            input.run,
                            input.attempt,
                            detail,
                            input.fence,
                        );
                    }
                    store.transition_attempt(
                        CommandId::new(),
                        input.run,
                        input.attempt,
                        attempt,
                        input.fence,
                    )
                })
                .await
            {
                return Some(error);
            }
            runtime
                .store_call(move |store| {
                    store.transition_run(CommandId::new(), input.run, run, input.fence)
                })
                .await
        }
    };

    result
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
    fence: OwnerFence,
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
        || obligation.owner != fence.seat
        || obligation.blocked_reason.is_some()
    {
        return Ok(None);
    }

    let source_item = match runtime
        .store_call(move |store| store.run_source_obligation(run, attempt, fence))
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
    fence: OwnerFence,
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
        || obligation.owner != fence.seat
        || obligation.blocked_reason.is_some()
    {
        return Ok(());
    }

    runtime
        .complete_work_with_evidence(
            CommandId::new(),
            project,
            task,
            item,
            snapshot.revision,
            fence,
            vec![evidence],
        )
        .await?;
    Ok(())
}
