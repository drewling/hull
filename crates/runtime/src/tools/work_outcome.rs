use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope, schema};
use crate::{CommandId, ContentBlock, Runtime, RuntimeError, ToolExecutionContext};
use hull_core::{ArtifactRef, ProjectId, RunTarget, TaskId, ToolCall, ToolOutcome, ToolSchema};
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
        Self::new(std::sync::Arc::new(
            super::work_outcome::ProjectCompleteWork { schema, project },
        ))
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
        Self::new(std::sync::Arc::new(
            super::work_outcome::ProjectCancelWork { schema, project },
        ))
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
        call,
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
        call,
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
    call: &ToolCall,
    declaration: WorkOutcomeDeclaration,
) -> ToolOutcome {
    let kind = declaration.kind();
    let RunTarget::Project { project, task } = context.run.target else {
        return kind.rejected();
    };
    let command_id = CommandId::from_uuid(call.id().as_uuid());
    let snapshot = match runtime
        .work_snapshot(project, task, crate::workflows::WORK_SNAPSHOT_LIMIT)
        .await
    {
        Ok(snapshot) if snapshot.task == task && snapshot.scope.project() == project => snapshot,
        Ok(_) => return kind.rejected(),
        Err(error) => return work_command_failure(error, kind),
    };
    if snapshot.completion.is_some() || snapshot.cancellation.is_some() {
        return kind.rejected();
    }
    let mut active = snapshot.obligations.iter().filter(|obligation| {
        obligation.owner == context.run.owner
            && obligation.state == QueueItemState::Pending
            && obligation.blocked_reason.is_none()
    });
    let Some(item) = active.next().map(|obligation| obligation.id) else {
        return kind.rejected();
    };
    if active.next().is_some() {
        return kind.rejected();
    }
    let run = context.run.run;
    let attempt = context.attempt;
    let expected_revision = snapshot.revision;
    let evidence = declaration.evidence().to_vec();
    if runtime
        .verify_work_artifacts(project, task, evidence.clone())
        .await
        .is_err()
    {
        return kind.rejected();
    }
    let result = match declaration {
        WorkOutcomeDeclaration::Completion { result, evidence } => {
            runtime
                .store_call(move |store| {
                    store.declare_work_completed(
                        command_id,
                        task,
                        item,
                        run,
                        attempt,
                        expected_revision,
                        context.run.owner,
                        result,
                        evidence,
                    )
                })
                .await
        }
        WorkOutcomeDeclaration::Cancellation { reason, evidence } => {
            runtime
                .store_call(move |store| {
                    store.declare_work_cancelled(
                        command_id,
                        task,
                        item,
                        run,
                        attempt,
                        expected_revision,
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

fn invalid_cancellation_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_work_cancellation".into(),
        message: "cancellation needs a concise nonblank reason and up to 32 distinct attached evidence references".into(),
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

pub(super) struct ProjectCompleteWork {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCompleteWork {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                cancellation,
                ..
            } = invocation;
            Ok(crate::tools::work_outcome::complete_work(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
    }
}

pub(super) struct ProjectCancelWork {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
}

impl RuntimeTool for ProjectCancelWork {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                cancellation,
                ..
            } = invocation;
            Ok(crate::tools::work_outcome::cancel_work(
                runtime,
                tool_execution_context,
                &call,
                cancellation,
            )
            .await)
        })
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
