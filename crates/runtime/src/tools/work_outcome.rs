use super::{ToolRegistration, schema};
use crate::runtime_error::RuntimeStoreFailure;
use crate::{ContentBlock, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::TaskState;
use hull_core::{
    ArtifactRef, ProjectId, RunTarget, TaskId, ToolCall, ToolOutcome, WorkOutcomeAudience,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

impl ToolRegistration {
    /// Registers explicit completion of the active work item with a durable result.
    #[must_use]
    pub fn project_complete_work(project: ProjectId) -> Self {
        let schema = project_complete_work_schema();
        Self::new(std::sync::Arc::new(super::CompleteWorkTool {
            project,
            schema,
        }))
    }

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
struct CompleteWorkArguments {
    result: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
    audience: Option<WorkOutcomeAudience>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelWorkArguments {
    reason: String,
    #[serde(default)]
    evidence: Vec<ArtifactRef>,
}

enum WorkOutcomeDeclaration {
    Completion {
        result: String,
        evidence: Vec<ArtifactRef>,
        audience: Option<WorkOutcomeAudience>,
    },
    Cancellation {
        reason: String,
        evidence: Vec<ArtifactRef>,
    },
}

#[derive(Clone, Copy)]
enum WorkOutcomeKind {
    Completion,
    Cancellation,
}

impl WorkOutcomeDeclaration {
    fn kind(&self) -> WorkOutcomeKind {
        match self {
            Self::Completion { .. } => WorkOutcomeKind::Completion,
            Self::Cancellation { .. } => WorkOutcomeKind::Cancellation,
        }
    }

    fn evidence(&self) -> &[ArtifactRef] {
        match self {
            Self::Completion { evidence, .. } | Self::Cancellation { evidence, .. } => evidence,
        }
    }
}

impl WorkOutcomeKind {
    fn label(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Cancellation => "cancellation",
        }
    }

    fn success(self, task: TaskId) -> ToolOutcome {
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format!("Recorded the {} outcome for work {task}.", self.label()),
            }],
        }
    }

    fn rejected(self) -> ToolOutcome {
        let (code, message) = match self {
            Self::Completion => (
                "work_completion_rejected",
                "completion was rejected; verify this run owns the single unblocked final assignment and the evidence references are attached and available",
            ),
            Self::Cancellation => (
                "work_cancellation_rejected",
                "whole-work cancellation was rejected; verify this run owns the single unblocked final assignment, the work has no recorded outcome, and evidence references are attached and available",
            ),
        };
        ToolOutcome::Error {
            code: code.into(),
            message: message.into(),
        }
    }

    fn failed(self) -> ToolOutcome {
        ToolOutcome::Error {
            code: "work_outcome_failed".into(),
            message: format!("Recording work {} encountered an error.", self.label()),
        }
    }
}

pub(crate) async fn complete_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if !bounded_arguments(call.arguments(), "result") {
        return invalid_arguments();
    }
    let Ok(arguments) = serde_json::from_value::<CompleteWorkArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if !valid_arguments(&arguments) {
        return invalid_arguments();
    }

    let effect = context.effect.clone();
    let answer = arguments.result.clone();
    let outcome = record_work_outcome(
        runtime,
        context,
        WorkOutcomeDeclaration::Completion {
            result: arguments.result,
            evidence: arguments.evidence,
            audience: arguments.audience,
        },
    )
    .await;
    if matches!(outcome, ToolOutcome::Success { .. }) {
        effect.get_or_init(|| super::TurnEffect::Completed(answer));
    }
    outcome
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

    record_work_outcome(
        runtime,
        context,
        WorkOutcomeDeclaration::Cancellation {
            reason: arguments.reason,
            evidence: arguments.evidence,
        },
    )
    .await
}

async fn record_work_outcome(
    runtime: &Runtime,
    context: ToolExecutionContext,
    declaration: WorkOutcomeDeclaration,
) -> ToolOutcome {
    let kind = declaration.kind();
    let RunTarget::Project { project, task } = context.run.target else {
        return kind.rejected();
    };
    // The admitted turn already owns this read; public admission may be closed during Drain.
    let snapshot = match runtime
        .store_call(move |store| {
            store.work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        })
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return kind.rejected(),
        Err(error) => return work_command_failure(error, kind),
    };
    if snapshot.completion.is_some() || snapshot.cancellation.is_some() {
        return kind.rejected();
    }
    if snapshot.owner != context.run.owner
        || snapshot.state != TaskState::Pending
        || snapshot.blocked_reason.is_some()
    {
        return kind.rejected();
    }
    let run = context.run.run;
    let attempt = context.attempt;
    let evidence = declaration.evidence().to_vec();
    if let Err(error) = runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
    {
        return match error {
            RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_) => ToolOutcome::Error {
                code: "invalid_work_evidence".into(),
                message: "Evidence could not be verified as an internal Hull artifact; project files are not artifact references. Use only an explicitly supplied internal artifact reference, or omit evidence when none was supplied. No outcome was recorded.".into(),
            },
            error => work_command_failure(error, kind),
        };
    }
    let result = match declaration {
        WorkOutcomeDeclaration::Completion {
            result,
            evidence,
            audience,
        } => {
            let path_context = match runtime
                .resolved_seat_working_directory(project, context.run.owner)
                .await
            {
                Ok((folders, working_directory)) => Some(hull_core::MessagePathContext {
                    folders,
                    working_directory,
                }),
                Err(_) => {
                    tracing::warn!(%run, "work outcome path context unavailable");
                    None
                }
            };
            runtime
                .store_change(Some(project), None, move |store| {
                    store.declare_work_completed_with_context(
                        task,
                        run,
                        attempt,
                        context.run.owner,
                        result,
                        evidence,
                        audience,
                        path_context,
                    )
                })
                .await
        }
        WorkOutcomeDeclaration::Cancellation { reason, evidence } => {
            runtime
                .store_change(Some(project), None, move |store| {
                    store.declare_work_cancelled(
                        task,
                        run,
                        attempt,
                        context.run.owner,
                        reason,
                        evidence,
                    )
                })
                .await
        }
    };
    match result {
        Ok(_) => kind.success(task),
        Err(error) => work_command_failure(error, kind),
    }
}

fn bounded_arguments(arguments: &serde_json::Value, text_field: &str) -> bool {
    let Some(object) = arguments.as_object() else {
        return false;
    };
    if object
        .keys()
        .any(|key| key != text_field && key != "evidence" && key != "audience")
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

fn valid_arguments(arguments: &CompleteWorkArguments) -> bool {
    !arguments.result.trim().is_empty()
        && !arguments.result.contains('\0')
        && valid_evidence(&arguments.evidence)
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

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_outcome".into(),
        message: "completion needs a nonblank result and distinct attached evidence references; this call recorded no outcome".into(),
    }
}

fn invalid_cancellation_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_cancellation".into(),
        message: "cancellation needs a nonblank reason and distinct attached evidence references; this call recorded no outcome".into(),
    }
}

fn work_command_failure(error: RuntimeError, kind: WorkOutcomeKind) -> ToolOutcome {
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
            kind.rejected()
        }
        _ => kind.failed(),
    }
}

pub(crate) fn project_complete_work_schema() -> hull_core::ToolSchema {
    schema(
        "project.complete_work",
        serde_json::json!({
            "type": "object",
            "description": "Declare the delivered result of this task and close its final active assignment. Call it with the deliverable as the result when the requested outcome, or an independently useful part of it, is delivered; never for an ordinary chat reply, progress, a plan, or an explanation of why work stopped. The result returns to the sender automatically unless you already replied with final=true. If explicit delivery was requested or you passed the work on, send the result with send_message final=true first. The result becomes your final answer, so do not restate it, and no further tools can run. This is not user acceptance. Do not use when another assignment is pending or blocked.",
            "properties": {
                "result": {"type": "string", "description": "Start with one short sentence saying what changed for the user. Include necessary evidence and limitations below it. Keep progress logs in chat."},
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
                },
                "audience": {"type": "string", "enum": ["user", "team"], "description": "Use user for a result the user requested separately, including a delegated part. Use team for internal handoffs, checks and summaries of another delivery. Omit to infer from the requester."}
            },
            "required": ["result"],
            "additionalProperties": false
        }),
    )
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
