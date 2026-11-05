use super::{ToolBackend, ToolRegistration, schema};
use crate::{CommandId, ContentBlock, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::{ArtifactRef, ProjectId, TaskId, ToolCall, ToolOutcome};
use hull_store::QueueItemState;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

impl ToolRegistration {
    /// Registers explicit completion of the active work item with a durable result.
    #[must_use]
    pub fn project_complete_work(project: ProjectId) -> Self {
        let schema = schema(
            "project.complete_work",
            serde_json::json!({
                "type": "object",
                "description": "Declare the outcome of this task and close its final active assignment. This is not user acceptance. Do not use when another assignment is pending or blocked.",
                "properties": {
                    "result": {"type": "string", "maxLength": 8192, "description": "A concise, nonblank account of what this work produced or established."},
                    "evidence": {
                        "type": "array",
                        "maxItems": 32,
                        "description": "Optional artifact references already attached to this exact active assignment. These are verified before recording; use an empty list when none apply.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content_hash": {"type": "string"},
                                "media_type": {"type": ["string", "null"]}
                            },
                            "required": ["path", "content_hash", "media_type"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["result"],
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::ProjectCompleteWork { project },
            schema,
        }
    }

    /// Registers a durable cancellation declaration for the whole active work item.
    #[must_use]
    pub fn project_cancel_work(project: ProjectId) -> Self {
        let schema = schema(
            "project.cancel_work",
            serde_json::json!({
                "type": "object",
                "description": "Record cancellation of this entire task as its durable work outcome. This does not stop the current run or close an individual assignment.",
                "properties": {
                    "reason": {"type": "string", "maxLength": 8192, "description": "A concise, nonblank reason the whole task was canceled."},
                    "evidence": {
                        "type": "array",
                        "maxItems": 32,
                        "description": "Optional artifact references already attached to this exact active assignment. These are verified before recording; use an empty list when none apply.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content_hash": {"type": "string"},
                                "media_type": {"type": ["string", "null"]}
                            },
                            "required": ["path", "content_hash", "media_type"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["reason"],
                "additionalProperties": false
            }),
        );
        Self {
            backend: ToolBackend::ProjectCancelWork { project },
            schema,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteWorkArguments {
    result: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelWorkArguments {
    reason: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
}

pub(crate) async fn complete_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "work completion was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CompleteWorkArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if !valid_arguments(&arguments) {
        return invalid_arguments();
    }

    let task = context.run.task;
    let project = context.run.scope.project();
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let fence = context.run.owner;
    match replay_completion(runtime, &context, command_id, &arguments).await {
        Ok(true) => return completion_success(task),
        Ok(false) => {}
        Err(error) => return command_failure(error),
    }
    let snapshot = match runtime
        .work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return completion_rejected(),
        Err(error) => return command_failure(error),
    };
    if snapshot.completion.is_some() {
        return completion_rejected();
    }
    let mut active = snapshot.obligations.iter().filter(|obligation| {
        obligation.owner == context.run.owner.seat
            && obligation.state == QueueItemState::Pending
            && obligation.blocked_reason.is_none()
    });
    let Some(item) = active.next().map(|obligation| obligation.id) else {
        return completion_rejected();
    };
    if active.next().is_some() {
        return completion_rejected();
    }
    let run = context.run.run;
    let attempt = context.attempt;
    let expected_revision = snapshot.revision;
    let result = arguments.result;
    let evidence = arguments.evidence;
    if runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
        .is_err()
    {
        return completion_rejected();
    }
    match runtime
        .store_call(move |store| {
            store.declare_work_completed(
                command_id,
                task,
                item,
                run,
                attempt,
                expected_revision,
                fence,
                result,
                evidence,
            )
        })
        .await
    {
        Ok(_) => completion_success(task),
        Err(error) => command_failure(error),
    }
}

pub(crate) async fn cancel_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "work cancellation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CancelWorkArguments>(call.arguments().clone())
    else {
        return invalid_cancellation_arguments();
    };
    if !valid_cancellation_arguments(&arguments) {
        return invalid_cancellation_arguments();
    }

    let task = context.run.task;
    let project = context.run.scope.project();
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let fence = context.run.owner;
    match replay_cancellation(runtime, &context, command_id, &arguments).await {
        Ok(true) => return cancellation_success(task),
        Ok(false) => {}
        Err(error) => return cancellation_command_failure(error),
    }
    let snapshot = match runtime
        .work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return cancellation_rejected(),
        Err(error) => return cancellation_command_failure(error),
    };
    if snapshot.completion.is_some() || snapshot.cancellation.is_some() {
        return cancellation_rejected();
    }
    let mut active = snapshot.obligations.iter().filter(|obligation| {
        obligation.owner == context.run.owner.seat
            && obligation.state == QueueItemState::Pending
            && obligation.blocked_reason.is_none()
    });
    let Some(item) = active.next().map(|obligation| obligation.id) else {
        return cancellation_rejected();
    };
    if active.next().is_some() {
        return cancellation_rejected();
    }
    let run = context.run.run;
    let attempt = context.attempt;
    let expected_revision = snapshot.revision;
    let reason = arguments.reason;
    let evidence = arguments.evidence;
    if runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
        .is_err()
    {
        return cancellation_rejected();
    }
    match runtime
        .store_call(move |store| {
            store.declare_work_cancelled(
                command_id,
                task,
                item,
                run,
                attempt,
                expected_revision,
                fence,
                reason,
                evidence,
            )
        })
        .await
    {
        Ok(_) => cancellation_success(task),
        Err(error) => cancellation_command_failure(error),
    }
}

async fn replay_completion(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    command_id: CommandId,
    arguments: &CompleteWorkArguments,
) -> Result<bool, RuntimeError> {
    let context = context.clone();
    let result = arguments.result.clone();
    let evidence = arguments.evidence.clone();
    runtime
        .store_call(move |store| {
            store.replay_work_outcome(hull_store::WorkOutcomeReplayInput {
                command_id,
                scope: &context.run.scope,
                task: context.run.task,
                run: context.run.run,
                attempt: context.attempt,
                fence: context.run.owner,
                result: &result,
                evidence: &evidence,
            })
        })
        .await
        .map(|receipt| receipt.is_some())
}

async fn replay_cancellation(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    command_id: CommandId,
    arguments: &CancelWorkArguments,
) -> Result<bool, RuntimeError> {
    let context = context.clone();
    let reason = arguments.reason.clone();
    let evidence = arguments.evidence.clone();
    runtime
        .store_call(move |store| {
            store.replay_work_cancellation(hull_store::WorkCancellationReplayInput {
                command_id,
                scope: &context.run.scope,
                task: context.run.task,
                run: context.run.run,
                attempt: context.attempt,
                fence: context.run.owner,
                reason: &reason,
                evidence: &evidence,
            })
        })
        .await
        .map(|receipt| receipt.is_some())
}

fn completion_success(task: TaskId) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format!("Recorded the completion outcome for work {task}."),
        }],
    }
}

fn cancellation_success(task: TaskId) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format!("Recorded the cancellation outcome for work {task}."),
        }],
    }
}

fn valid_arguments(arguments: &CompleteWorkArguments) -> bool {
    !arguments.result.trim().is_empty()
        && !arguments.result.contains('\0')
        && arguments.result.len() <= 8 * 1024
        && valid_evidence(&arguments.evidence)
}

fn valid_cancellation_arguments(arguments: &CancelWorkArguments) -> bool {
    !arguments.reason.trim().is_empty()
        && !arguments.reason.contains('\0')
        && arguments.reason.len() <= 8 * 1024
        && valid_evidence(&arguments.evidence)
}

fn valid_evidence(evidence: &[ArtifactRef]) -> bool {
    evidence.len() <= 32
        && !evidence
            .iter()
            .enumerate()
            .any(|(index, artifact)| evidence[..index].contains(artifact))
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_outcome".into(),
        message: "completion needs a concise nonblank result and up to 32 distinct attached evidence references".into(),
    }
}

fn completion_rejected() -> ToolOutcome {
    ToolOutcome::Error {
        code: "work_completion_rejected".into(),
        message: "completion was rejected; verify this run owns the single unblocked final assignment and the evidence references are attached and available".into(),
    }
}

fn invalid_cancellation_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_cancellation".into(),
        message: "cancellation needs a concise nonblank reason and up to 32 distinct attached evidence references".into(),
    }
}

fn cancellation_rejected() -> ToolOutcome {
    ToolOutcome::Error {
        code: "work_cancellation_rejected".into(),
        message: "whole-work cancellation was rejected; verify this run owns the single unblocked final assignment, the work has no recorded outcome, and evidence references are attached and available".into(),
    }
}

fn command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            completion_rejected()
        }
        _ => ToolOutcome::Unknown {
            reason: "work completion outcome is uncertain; read project work before retrying"
                .into(),
        },
    }
}

fn cancellation_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(error)
            if !matches!(
                error,
                crate::StoreError::Sqlite(_)
                    | crate::StoreError::Io(_)
                    | crate::StoreError::Serialization(_)
                    | crate::StoreError::Poisoned
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            cancellation_rejected()
        }
        _ => ToolOutcome::Unknown {
            reason: "work cancellation outcome is uncertain; read project work before retrying"
                .into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CancelWorkArguments, CompleteWorkArguments, valid_arguments, valid_cancellation_arguments,
    };

    #[test]
    fn completion_result_limit_counts_utf8_bytes() {
        assert!(valid_arguments(&CompleteWorkArguments {
            result: "é".repeat(4 * 1024),
            evidence: Vec::new(),
        }));
        assert!(!valid_arguments(&CompleteWorkArguments {
            result: "é".repeat(4 * 1024 + 1),
            evidence: Vec::new(),
        }));
    }

    #[test]
    fn cancellation_reason_limit_counts_utf8_bytes() {
        assert!(valid_cancellation_arguments(&CancelWorkArguments {
            reason: "é".repeat(4 * 1024),
            evidence: Vec::new(),
        }));
        assert!(!valid_cancellation_arguments(&CancelWorkArguments {
            reason: "é".repeat(4 * 1024 + 1),
            evidence: Vec::new(),
        }));
    }
}
