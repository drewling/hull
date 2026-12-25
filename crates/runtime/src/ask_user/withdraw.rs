use hull_core::{ContentHash, DecisionId, ToolCall, ToolOutcome, ToolSchema};
use hull_store::{DecisionErrorKind, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::{
    RuntimeError,
    runtime_error::RuntimeStoreFailure,
    tools::{
        RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration,
        messaging::FinalAnswer, tool_error,
    },
};

const MAX_REASON_BYTES: usize = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    decision_id: DecisionId,
    reason: String,
}

struct WithdrawQuestionTool {
    schema: ToolSchema,
}

pub(crate) fn tool_registration() -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "description": "Withdraw your own open Inbox question that no longer needs an answer. The user sees the reason. Does not start a turn of yours.",
        "properties": {
            "decision_id": {"type": "string", "description": "The decision_id project.ask_user returned."},
            "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON_BYTES, "description": "Why the question is no longer needed, in one or two plain sentences."}
        },
        "required": ["decision_id", "reason"],
        "additionalProperties": false
    });
    let schema_hash = ContentHash::sha256(
        &serde_json::to_vec(&schema_value).map_err(|_| RuntimeError::InvalidToolRegistration)?,
    );
    Ok(ToolRegistration::new(Arc::new(WithdrawQuestionTool {
        schema: ToolSchema {
            name: "withdraw_question".to_owned(),
            version: 1,
            schema: schema_value,
            schema_hash,
        },
    })))
}

impl RuntimeTool for WithdrawQuestionTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let Ok(arguments) = serde_json::from_value::<Arguments>(call.arguments().clone())
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "decision_id must be a decision ID and reason a string.",
                ));
            };
            let reason = arguments.reason.trim().to_owned();
            if reason.is_empty() || reason.len() > MAX_REASON_BYTES {
                return Ok(tool_error(
                    "invalid_arguments",
                    "reason must be between 1 and 512 bytes.",
                ));
            }
            let (owner, project) = (context.run.owner, context.run.project());
            let decision = arguments.decision_id;
            let changes = context.runtime.inner.changes.clone();
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            // Once withdrawn, the work it held up is answered even if this turn is stopped.
            let result = context
                .runtime
                .store_call(move |store| {
                    let asked = store.withdraw_decision(decision, owner, project, &reason)?;
                    drop(changes.send(crate::RuntimeChange::Data {
                        project,
                        decision: Some(decision),
                    }));
                    Ok(asked)
                })
                .await;
            match result {
                Ok(asked) => {
                    if let (Some((run, task)), Some(project)) = (asked, project) {
                        context
                            .runtime
                            .answer_withdrawn_work(
                                context.run.run,
                                FinalAnswer {
                                    run,
                                    project,
                                    tasks: vec![task],
                                    seat: owner,
                                },
                            )
                            .await;
                    }
                    Ok(crate::tools::tool_success(
                        serde_json::to_string(
                            &json!({"decision_id": decision, "outcome": "withdrawn"}),
                        )
                        .map_err(|_| ToolFailure)?,
                    ))
                }
                Err(RuntimeError::Store(RuntimeStoreFailure(error))) => Ok(store_error(&error)),
                Err(_) => Ok(tool_error(
                    "inbox_unavailable",
                    "The Inbox question could not be withdrawn.",
                )),
            }
        })
    }
}

impl crate::Runtime {
    /// Clears questions withdrawn because what they were about is gone, and tells whoever asked
    /// for the work that stopped on one.
    pub(crate) async fn settle_withdrawn_questions(
        &self,
        withdrawing: hull_core::RunId,
        questions: Vec<hull_store::WithdrawnQuestion>,
    ) {
        for question in questions {
            drop(self.inner.changes.send(crate::RuntimeChange::Data {
                project: question.project,
                decision: Some(question.decision),
            }));
            if let (Some((run, task)), Some(project)) = (question.asked, question.project) {
                self.answer_withdrawn_work(
                    withdrawing,
                    FinalAnswer {
                        run,
                        project,
                        tasks: vec![task],
                        seat: question.requester,
                    },
                )
                .await;
            }
        }
    }
}

fn store_error(error: &StoreError) -> ToolOutcome {
    use StoreError::Decision;
    if error.is_kind(&Decision(DecisionErrorKind::NotFound))
        || error.is_kind(&Decision(DecisionErrorKind::NotAuthorized))
    {
        tool_error(
            "not_found",
            "No open question of yours has that decision_id.",
        )
    } else if error.is_kind(&Decision(DecisionErrorKind::InvalidState)) {
        tool_error(
            "not_open",
            "That question was already answered or withdrawn.",
        )
    } else {
        tool_error(
            "inbox_unavailable",
            "The Inbox question could not be withdrawn.",
        )
    }
}
