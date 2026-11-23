use super::{ToolBackend, ToolRegistration, schema};
use crate::{ContentBlock, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::TaskState;
use hull_core::{ArtifactRef, ProjectId, RunTarget, TaskId, ToolCall, ToolOutcome};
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
                "description": format!("Declare the outcome of this task and close its final active assignment. If you owe a result to the delegating seat, send it with send_message before calling this tool. After successful completion no further tools can run. This is not user acceptance. Do not use when another assignment is pending or blocked. The combined JSON result and evidence must not exceed {} bytes.", hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES),
                "properties": {
                    "result": {"type": "string", "maxLength": hull_store::MAX_WORK_OUTCOME_BYTES, "description": format!("A nonblank account of what this work produced or established, at most {} UTF-8 bytes.", hull_store::MAX_WORK_OUTCOME_BYTES)},
                    "evidence": {
                        "type": "array",
                        "maxItems": hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS,
                        "description": "Optional internal Hull artifact references explicitly provided to you, up to the disclosed Store bound. Preserve any integrity commitment exactly. Ordinary project files are not artifact references. Do not invent paths or hashes; omit this field or use an empty list when no internal artifact reference was supplied.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content_hash": {"type": "string"},
                                "media_type": {"type": ["string", "null"]},
                                "integrity_commitment": {
                                    "type": ["object", "null"],
                                    "properties": {
                                        "version": {"type": "integer"},
                                        "chunk_size_bytes": {"type": "integer"},
                                        "total_bytes": {"type": "integer"},
                                        "merkle_root": {"type": "string"}
                                    },
                                    "required": ["version", "chunk_size_bytes", "total_bytes", "merkle_root"],
                                    "additionalProperties": false
                                }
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
                "description": format!("Record cancellation of this entire task as its durable work outcome. This does not stop the current run or close an individual assignment. The combined JSON reason and evidence must not exceed {} bytes.", hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES),
                "properties": {
                    "reason": {"type": "string", "maxLength": hull_store::MAX_WORK_OUTCOME_BYTES, "description": format!("A nonblank reason the whole task was canceled, at most {} UTF-8 bytes.", hull_store::MAX_WORK_OUTCOME_BYTES)},
                    "evidence": {
                        "type": "array",
                        "maxItems": hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS,
                        "description": "Optional internal Hull artifact references explicitly provided to you, up to the disclosed Store bound. Preserve any integrity commitment exactly. Ordinary project files are not artifact references. Do not invent paths or hashes; omit this field or use an empty list when no internal artifact reference was supplied.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content_hash": {"type": "string"},
                                "media_type": {"type": ["string", "null"]},
                                "integrity_commitment": {
                                    "type": ["object", "null"],
                                    "properties": {
                                        "version": {"type": "integer"},
                                        "chunk_size_bytes": {"type": "integer"},
                                        "total_bytes": {"type": "integer"},
                                        "merkle_root": {"type": "string"}
                                    },
                                    "required": ["version", "chunk_size_bytes", "total_bytes", "merkle_root"],
                                    "additionalProperties": false
                                }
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

enum WorkOutcomeDeclaration {
    Completion {
        result: String,
        evidence: Vec<ArtifactRef>,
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

    fn uncertain(self) -> ToolOutcome {
        ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: format!(
                "work {} outcome is uncertain; read project work before retrying",
                self.label()
            ),
        }
    }
}

pub(crate) async fn complete_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if let Some(outcome) = work_outcome_not_started(&cancellation, WorkOutcomeKind::Completion) {
        return outcome;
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

    record_work_outcome(
        runtime,
        context,
        WorkOutcomeDeclaration::Completion {
            result: arguments.result,
            evidence: arguments.evidence,
        },
    )
    .await
}

pub(crate) async fn cancel_work(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if let Some(outcome) = work_outcome_not_started(&cancellation, WorkOutcomeKind::Cancellation) {
        return outcome;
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

fn work_outcome_not_started(
    cancellation: &CancellationToken,
    kind: WorkOutcomeKind,
) -> Option<ToolOutcome> {
    cancellation.is_cancelled().then(|| ToolOutcome::Error {
        code: "outcome_unknown".into(),
        message: format!("work {} was admitted but did not start", kind.label()),
    })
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
        WorkOutcomeDeclaration::Completion { result, evidence } => {
            runtime
                .store_change(Some(project), None, move |store| {
                    store.declare_work_completed(
                        task,
                        run,
                        attempt,
                        context.run.owner,
                        result,
                        evidence,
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
        Some(serde_json::Value::Array(evidence))
            if evidence.len() <= hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS =>
        {
            evidence.as_slice()
        }
        Some(_) => return false,
    };
    !text.trim().is_empty()
        && !text.contains('\0')
        && text.len() <= hull_store::MAX_WORK_OUTCOME_BYTES
        && hull_core::json_size::serialized_json_fits(
            &(text, evidence),
            hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES,
        )
        .unwrap_or(false)
}

fn valid_arguments(arguments: &CompleteWorkArguments) -> bool {
    !arguments.result.trim().is_empty()
        && !arguments.result.contains('\0')
        && arguments.result.len() <= hull_store::MAX_WORK_OUTCOME_BYTES
        && valid_evidence(&arguments.result, &arguments.evidence)
}

fn valid_cancellation_arguments(arguments: &CancelWorkArguments) -> bool {
    !arguments.reason.trim().is_empty()
        && !arguments.reason.contains('\0')
        && arguments.reason.len() <= hull_store::MAX_WORK_OUTCOME_BYTES
        && valid_evidence(&arguments.reason, &arguments.evidence)
}

fn valid_evidence(result: &str, evidence: &[ArtifactRef]) -> bool {
    evidence.len() <= hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS
        && !evidence
            .iter()
            .enumerate()
            .any(|(index, artifact)| evidence[..index].contains(artifact))
        && hull_core::json_size::serialized_json_fits(
            &(result, evidence),
            hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES,
        )
        .unwrap_or(false)
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_outcome".into(),
        message: format!(
            "completion needs a nonblank result of at most {} UTF-8 bytes, up to {} distinct attached evidence references, and at most {} bytes for the combined JSON result and evidence; this call recorded no outcome",
            hull_store::MAX_WORK_OUTCOME_BYTES,
            hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS,
            hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES
        ),
    }
}

fn invalid_cancellation_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_cancellation".into(),
        message: format!(
            "cancellation needs a nonblank reason of at most {} UTF-8 bytes, up to {} distinct attached evidence references, and at most {} bytes for the combined JSON reason and evidence; this call recorded no outcome",
            hull_store::MAX_WORK_OUTCOME_BYTES,
            hull_store::MAX_WORK_OUTCOME_EVIDENCE_REFS,
            hull_store::MAX_WORK_OUTCOME_PAYLOAD_BYTES
        ),
    }
}

fn work_command_failure(error: RuntimeError, kind: WorkOutcomeKind) -> ToolOutcome {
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
            kind.rejected()
        }
        _ => kind.uncertain(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CancelWorkArguments, CompleteWorkArguments, valid_arguments, valid_cancellation_arguments,
    };

    #[test]
    fn completion_result_limit_counts_utf8_bytes_without_serializing_to_a_buffer() {
        assert!(valid_arguments(&CompleteWorkArguments {
            result: "é".repeat((hull_store::MAX_WORK_OUTCOME_BYTES - 8) / 2),
            evidence: Vec::new(),
        }));
        assert!(!valid_arguments(&CompleteWorkArguments {
            result: "é".repeat(hull_store::MAX_WORK_OUTCOME_BYTES / 2 + 1),
            evidence: Vec::new(),
        }));
    }

    #[test]
    fn cancellation_reason_limit_counts_utf8_bytes() {
        assert!(valid_cancellation_arguments(&CancelWorkArguments {
            reason: "é".repeat((hull_store::MAX_WORK_OUTCOME_BYTES - 8) / 2),
            evidence: Vec::new(),
        }));
        assert!(!valid_cancellation_arguments(&CancelWorkArguments {
            reason: "é".repeat(hull_store::MAX_WORK_OUTCOME_BYTES / 2 + 1),
            evidence: Vec::new(),
        }));
    }

    #[test]
    fn oversized_evidence_is_rejected_before_outcome_verification() {
        let mut evidence = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new("output.txt").unwrap(),
            content_hash: hull_core::ContentHash::sha256(b"output"),
            media_type: Some("x".repeat(64 * 1024)),
            integrity_commitment: None,
        };
        for media_type in ["x".repeat(64 * 1024), "\\".repeat(32 * 1024)] {
            evidence.media_type = Some(media_type);
            assert!(!valid_arguments(&CompleteWorkArguments {
                result: "Completed output".into(),
                evidence: vec![evidence.clone()],
            }));
            assert!(!valid_cancellation_arguments(&CancelWorkArguments {
                reason: "Output is no longer needed".into(),
                evidence: vec![evidence.clone()],
            }));
        }
        evidence.media_type = Some("text/plain".into());
        assert!(valid_arguments(&CompleteWorkArguments {
            result: "Completed output".into(),
            evidence: vec![evidence],
        }));
    }
}
