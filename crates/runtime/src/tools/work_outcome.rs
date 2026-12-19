use super::{ToolRegistration, schema};
use crate::runtime_error::RuntimeStoreFailure;
use crate::{ContentBlock, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::TaskState;
use hull_core::{ArtifactRef, ProjectId, RunTarget, ToolCall, ToolOutcome};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

impl ToolRegistration {
    /// Registers a durable cancellation declaration for the whole active work item.
    #[must_use]
    pub fn project_cancel_work(project: ProjectId) -> Self {
        let schema = project_cancel_work_schema();
        Self::new(std::sync::Arc::new(super::CancelWorkTool {
            project,
            schema,
        }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelWorkArguments {
    reason: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
}

fn rejected() -> ToolOutcome {
    ToolOutcome::Error {
        code: "work_cancellation_rejected".into(),
        message: "whole-work cancellation was rejected; verify this run owns the single unblocked final assignment, the work has no recorded outcome, and evidence references are attached and available".into(),
    }
}

fn failed() -> ToolOutcome {
    ToolOutcome::Error {
        code: "work_outcome_failed".into(),
        message: "Recording work cancellation encountered an error.".into(),
    }
}

pub(crate) async fn cancel_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if !bounded_arguments(call.arguments(), "reason") {
        return invalid_cancellation_arguments();
    }
    let Ok(arguments) = serde_json::from_value::<CancelWorkArguments>(call.arguments().clone())
    else {
        return invalid_cancellation_arguments();
    };
    if !valid_cancellation_arguments(&arguments) {
        return invalid_cancellation_arguments();
    }

    let CancelWorkArguments { reason, evidence } = arguments;
    let RunTarget::Project { project, task } = context.run.target else {
        return rejected();
    };
    // The admitted turn already owns this read; public admission may be closed during Drain.
    let snapshot = match runtime
        .store_call(move |store| {
            store.work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        })
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return rejected(),
        Err(error) => return work_command_failure(error),
    };
    if snapshot.completion.is_some() || snapshot.cancellation.is_some() {
        return rejected();
    }
    if snapshot.owner != context.run.owner
        || snapshot.state != TaskState::Pending
        || snapshot.blocked_reason.is_some()
    {
        return rejected();
    }
    let run = context.run.run;
    let attempt = context.attempt;
    if let Err(error) = runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
    {
        return match error {
            RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_) => ToolOutcome::Error {
                code: "invalid_work_evidence".into(),
                message: "Evidence could not be verified as an internal Hull artifact; project files are not artifact references. Use only an explicitly supplied internal artifact reference, or omit evidence when none was supplied. No outcome was recorded.".into(),
            },
            error => work_command_failure(error),
        };
    }
    let owner = context.run.owner;
    match runtime
        .store_change(Some(project), None, move |store| {
            store.declare_work_cancelled(task, run, attempt, owner, reason, evidence)
        })
        .await
    {
        Ok(_) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Recorded the cancellation outcome for work {task}."),
            }],
        },
        Err(error) => work_command_failure(error),
    }
}

fn bounded_arguments(arguments: &serde_json::Value, text_field: &str) -> bool {
    let Some(object) = arguments.as_object() else {
        return false;
    };
    if object
        .keys()
        .any(|key| key != text_field && key != "evidence")
    {
        return false;
    }
    let Some(text) = object.get(text_field).and_then(serde_json::Value::as_str) else {
        return false;
    };
    let empty: [serde_json::Value; 0] = [];
    let evidence = match object.get("evidence") {
        None => &empty[..],
        Some(serde_json::Value::Array(evidence)) => evidence.as_slice(),
        Some(_) => return false,
    };
    !text.trim().is_empty()
        && !text.contains('\0')
        && evidence.iter().all(serde_json::Value::is_object)
}

fn valid_cancellation_arguments(arguments: &CancelWorkArguments) -> bool {
    !arguments.reason.trim().is_empty()
        && !arguments.reason.contains('\0')
        && valid_evidence(&arguments.evidence)
}

fn valid_evidence(evidence: &[ArtifactRef]) -> bool {
    !evidence
        .iter()
        .enumerate()
        .any(|(index, artifact)| evidence[..index].contains(artifact))
}

fn invalid_cancellation_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_cancellation".into(),
        message: "cancellation needs a nonblank reason and distinct attached evidence references; this call recorded no outcome".into(),
    }
}

fn work_command_failure(error: RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::Store(RuntimeStoreFailure(error))
            if !matches!(
                error,
                crate::StoreError::Persistence(hull_store::PersistenceError::Sqlite(_))
                    | crate::StoreError::Persistence(hull_store::PersistenceError::Io(_))
                    | crate::StoreError::Persistence(hull_store::PersistenceError::Serialization(
                        _
                    ))
                    | crate::StoreError::Persistence(hull_store::PersistenceError::Poisoned)
                    | crate::StoreError::Caused { .. }
            ) =>
        {
            rejected()
        }
        _ => failed(),
    }
}

pub(crate) fn project_cancel_work_schema() -> hull_core::ToolSchema {
    schema(
        "project.cancel_work",
        serde_json::json!({
            "type": "object",
            "description": "Record cancellation of this entire task as its durable work outcome. This does not stop the current run or close an individual assignment.",
            "properties": {
                "reason": {"type": "string", "description": "A nonblank reason the whole task was canceled."},
                "evidence": {
                    "type": "array",
                    "description": "Optional internal Hull artifact references explicitly provided to you. Ordinary project files are not artifact references. Do not invent paths or hashes; omit this field or use an empty list when no internal artifact reference was supplied.",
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
    )
}
