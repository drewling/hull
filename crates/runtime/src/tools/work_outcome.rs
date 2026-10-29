use super::{ToolBackend, ToolRegistration, schema};
use crate::{
    CommandId, ContentBlock, ProjectOperationRef, Runtime, RuntimeError, ToolExecutionContext,
};
use hull_core::{Actor, ArtifactRef, ProjectId, ToolCall, ToolOutcome};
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteWorkArguments {
    result: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
}

pub(crate) async fn complete_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
    operation: ProjectOperationRef,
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
    let snapshot = match runtime
        .work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return completion_rejected(),
        Err(error) => return command_failure(error),
    };
    let (item, run, attempt, expected_revision, replay_only) =
        if let Some(completion) = snapshot.completion.as_ref() {
            if completion.actor != Actor::Seat(context.run.owner.seat)
                || completion.source_run != context.run.run
                || completion.source_attempt != context.attempt
            {
                return completion_rejected();
            }
            let Some(expected_revision) = completion.revision.checked_sub(1) else {
                return completion_rejected();
            };
            (
                completion.source_item,
                completion.source_run,
                completion.source_attempt,
                expected_revision,
                true,
            )
        } else {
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
            (
                item,
                context.run.run,
                context.attempt,
                snapshot.revision,
                false,
            )
        };

    let call_id = call.id().as_uuid();
    let command_id = CommandId::from_uuid(call_id);
    let fence = context.run.owner;
    let result = arguments.result;
    let evidence = arguments.evidence;
    let replay_result = result.clone();
    let replay_evidence = evidence.clone();
    match runtime
        .store_call(move |store| {
            store.work_outcome_receipt(
                command_id,
                task,
                item,
                run,
                attempt,
                expected_revision,
                fence,
                &replay_result,
                &replay_evidence,
            )
        })
        .await
    {
        Ok(Some(_)) => {
            return ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!("Recorded the completion outcome for work {task}."),
                }],
            };
        }
        Ok(None) => {}
        Err(error) => return command_failure(error),
    }

    if replay_only {
        return completion_rejected();
    }
    if runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
        .is_err()
    {
        return completion_rejected();
    }
    match runtime
        .store_call(move |store| {
            store.declare_work_completed_with_permit(
                command_id,
                task,
                item,
                run,
                attempt,
                expected_revision,
                fence,
                result,
                evidence,
                &operation,
            )
        })
        .await
    {
        Ok(_) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Recorded the completion outcome for work {task}."),
            }],
        },
        Err(error) => command_failure(error),
    }
}

fn valid_arguments(arguments: &CompleteWorkArguments) -> bool {
    !arguments.result.trim().is_empty()
        && !arguments.result.contains('\0')
        && arguments.result.len() <= 8 * 1024
        && arguments.evidence.len() <= 32
        && !arguments
            .evidence
            .iter()
            .enumerate()
            .any(|(index, artifact)| arguments.evidence[..index].contains(artifact))
}

#[cfg(test)]
mod tests {
    use super::{CompleteWorkArguments, valid_arguments};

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
