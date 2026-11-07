use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, CommandId, ContentBlock, ContentHash, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionRouteHop, DecisionState, DecisionUrgency,
    OwnerFence, ProjectRelativePath, ReviewLink, Timestamp, ToolCall, ToolCallId, ToolOutcome,
    ToolSchema,
};
use hull_store::{CreateDecisionForRunInput, Store, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::{
    RuntimeError,
    tools::{RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration},
};

const TOOL_NAME: &str = "project.ask_user";
const MAX_OPTIONS: usize = 8;
const MAX_REFERENCES: usize = 8;
const MAX_QUESTION_BYTES: usize = 4_096;
const MAX_OPTION_LABEL_BYTES: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskUserArguments {
    question: String,
    options: Vec<String>,
    #[serde(default)]
    references: Vec<ReviewReferenceInput>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ReviewReferenceInput {
    Url {
        target: String,
        label: String,
    },
    ProjectFile {
        target: String,
        label: String,
    },
    Artifact {
        label: String,
        artifact: StrictArtifactRef,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictArtifactRef {
    path: ProjectRelativePath,
    content_hash: ContentHash,
}

struct AskUserTool {
    store: Arc<Mutex<Option<Store>>>,
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    artifact_root: PathBuf,
    schema: ToolSchema,
}

pub(super) fn tool_registration(
    store: Arc<Mutex<Option<Store>>>,
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    artifact_root: PathBuf,
) -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "description": "Create an Inbox question with optional inert review references. This does not open a reference, deliver externally, or imply an answer.",
        "properties": {
            "question": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_QUESTION_BYTES,
                "description": "The question to record in the project's Inbox."
            },
            "options": {
                "type": "array",
                "description": "Provide at least two distinct choices for the Inbox question.",
                "maxItems": MAX_OPTIONS,
                "items": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_OPTION_LABEL_BYTES
                }
            },
            "references": {
                "type": "array",
                "maxItems": MAX_REFERENCES,
                "items": {
                    "oneOf": [
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"type": "string", "enum": ["url"]},
                                "target": {"type": "string", "maxLength": 2048},
                                "label": {"type": "string", "maxLength": 128}
                            },
                            "required": ["kind", "target", "label"],
                            "additionalProperties": false
                        },
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"type": "string", "enum": ["project_file"]},
                                "target": {"type": "string", "maxLength": 2048},
                                "label": {"type": "string", "maxLength": 128}
                            },
                            "required": ["kind", "target", "label"],
                            "additionalProperties": false
                        },
                        {
                            "type": "object",
                            "properties": {
                                "kind": {"type": "string", "enum": ["artifact"]},
                                "label": {"type": "string", "maxLength": 128},
                                "artifact": {
                                    "type": "object",
                                    "properties": {
                                        "path": {"type": "string", "maxLength": 2048},
                                        "content_hash": {"type": "string"}
                                    },
                                    "required": ["path", "content_hash"],
                                    "additionalProperties": false
                                }
                            },
                            "required": ["kind", "label", "artifact"],
                            "additionalProperties": false
                        }
                    ]
                }
            }
        },
        "required": ["question", "options"],
        "additionalProperties": false
    });
    let schema_hash = ContentHash::sha256(
        &serde_json::to_vec(&schema_value).map_err(|_| RuntimeError::InvalidToolRegistration)?,
    );
    Ok(ToolRegistration::new(Arc::new(AskUserTool {
        store,
        store_workers,
        artifact_root,
        schema: ToolSchema {
            name: TOOL_NAME.to_owned(),
            version: 1,
            schema: schema_value,
            schema_hash,
        },
    })))
}

impl RuntimeTool for AskUserTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        let store = match self.store.lock() {
            Ok(store) if store.is_some() => Some(self.store.clone()),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(error = %error, "ask-user store mutex is poisoned");
                None
            }
        };
        let store_workers = self.store_workers.clone();
        let artifact_root = self.artifact_root.clone();
        Box::pin(async move {
            let Some(store) = store else {
                return Ok(tool_error(
                    "runtime_unavailable",
                    "The Inbox service is no longer available.",
                ));
            };
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            let Ok(arguments) =
                serde_json::from_value::<AskUserArguments>(call.arguments().clone())
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "The question or its supported references are invalid.",
                ));
            };
            let run = context.run.run;
            let Ok(run_artifacts) = load_run_artifacts_for_run(
                store_workers.clone(),
                store.clone(),
                run,
                artifact_root,
            )
            .await
            else {
                return Ok(unknown_outcome());
            };
            let Ok(request) =
                build_decision_request(&context, call.id(), arguments, &run_artifacts)
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "The question or its supported references are invalid.",
                ));
            };
            let call_id = CommandId::from_uuid(call.id().as_uuid());
            let decision_id = request.id;
            let input = CreateDecisionForRunInput {
                command_id: call_id,
                run: context.run.run,
                attempt: context.attempt,
                actor: Actor::Seat(context.run.owner.seat),
                fence: OwnerFence::new(context.run.owner.seat, context.run.owner.generation),
                request,
            };
            let run = context.run.run;
            let attempt = context.attempt;
            let result = tokio::select! {
                () = cancellation.cancelled() => {
                    return Ok(unknown_outcome());
                },
                result = store_workers.call(
                    store,
                    move |store: Store| {
                        let source_obligation = store
                            .run_source_obligation(run, attempt, input.fence)
                            .map_err(RuntimeError::Store)?;
                        let mut input = input;
                        input.request.origin.obligation = source_obligation;
                        store
                            .create_decision_for_run(input)
                            .map_err(RuntimeError::Store)
                    },
                ) => result,
            };
            match result {
                Ok(_receipt) => {
                    let text = serde_json::to_string(&json!({
                        "decision_id": decision_id,
                        "outcome": "recorded"
                    }))
                    .map_err(|_| ToolFailure)?;
                    Ok(ToolOutcome::Success {
                        content: vec![ContentBlock::Text { text }],
                    })
                }
                Err(RuntimeError::Store(error)) => Ok(store_error(&error)),
                Err(RuntimeError::ShuttingDown) => Ok(tool_error(
                    "runtime_unavailable",
                    "The Inbox service is no longer available.",
                )),
                Err(_) => Ok(unknown_outcome()),
            }
        })
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Argument normalization and request construction stay together so malformed asks are rejected before Store admission."
)]
fn build_decision_request(
    context: &ToolExecutionContext,
    call_id: ToolCallId,
    arguments: AskUserArguments,
    run_artifacts: &[ArtifactRef],
) -> Result<DecisionRequest, ()> {
    if arguments.question.trim().is_empty()
        || arguments.question.chars().any(char::is_control)
        || arguments.question.len() > MAX_QUESTION_BYTES
        || !(2..=MAX_OPTIONS).contains(&arguments.options.len())
        || arguments.options.iter().any(|option| {
            option.trim().is_empty()
                || option.len() > MAX_OPTION_LABEL_BYTES
                || option.chars().any(char::is_control)
        })
        || arguments.references.len() > MAX_REFERENCES
    {
        return Err(());
    }

    let mut review_links = Vec::new();
    let mut evidence = Vec::new();
    let mut referenced_paths = HashSet::new();
    // Artifact selectors must match a canonical image reference in this run's committed
    // transcript. The model-supplied hash is only a selector, never persisted as authority.
    for reference in arguments.references {
        match reference {
            ReviewReferenceInput::Url { target, label } => {
                review_links.push(ReviewLink::Url { target, label });
            }
            ReviewReferenceInput::ProjectFile { target, label } => {
                let target = ProjectRelativePath::new(target).map_err(|_| ())?;
                if !referenced_paths.insert(target.as_str().to_owned()) {
                    return Err(());
                }
                review_links.push(ReviewLink::ProjectFile { target, label });
            }
            ReviewReferenceInput::Artifact { label, artifact } => {
                if !referenced_paths.insert(artifact.path.as_str().to_owned()) {
                    return Err(());
                }
                let source = run_artifacts
                    .iter()
                    .find(|source| {
                        source.path == artifact.path && source.content_hash == artifact.content_hash
                    })
                    .ok_or(())?;
                let trusted = ArtifactRef {
                    path: source.path.clone(),
                    content_hash: source.content_hash.clone(),
                    media_type: source.media_type.clone(),
                };
                review_links.push(ReviewLink::Artifact {
                    label,
                    target: trusted.clone(),
                });
                evidence.push(trusted);
            }
        }
    }

    let call_uuid = call_id.as_uuid();
    let created_at = call_uuid
        .get_timestamp()
        .and_then(|timestamp| {
            let (seconds, nanos) = timestamp.to_unix();
            i64::try_from(seconds)
                .ok()
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, nanos))
        })
        .map(Timestamp::from_utc)
        .ok_or(())?;
    let decision = DecisionId::from_uuid(call_uuid);
    let mut response_options = Vec::with_capacity(arguments.options.len());
    for (index, label) in arguments.options.into_iter().enumerate() {
        let mut option_key = b"project.ask_user.option.v1:".to_vec();
        option_key.extend_from_slice(&u32::try_from(index).map_err(|_| ())?.to_be_bytes());
        response_options.push(DecisionOption {
            id: DecisionOptionId::from_uuid(uuid::Uuid::new_v5(&call_uuid, &option_key)),
            response: DecisionResponseKind::Choose,
            label,
            constraints: Vec::new(),
            action: None,
        });
    }

    let seat = context.run.owner.seat;
    let request = DecisionRequest {
        id: decision,
        revision: hull_core::DecisionRevision::FIRST,
        scope: context.run.scope,
        created_at,
        origin: DecisionOrigin {
            task: Some(context.run.task),
            obligation: None,
            requester: seat,
            requester_generation: context.run.owner.generation,
        },
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: created_at,
            state: DecisionHopState::Current,
        }],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: arguments.question,
        response_options,
        evidence,
        proposal: None,
        review_links,
    };
    request.validate().map_err(|_| ())?;
    Ok(request)
}

async fn load_run_artifacts(
    artifact_root: PathBuf,
    records: Vec<hull_core::TranscriptRecord>,
) -> Result<Vec<ArtifactRef>, ()> {
    tokio::task::spawn_blocking(move || {
        let mut messages = Vec::with_capacity(records.len());
        for record in records {
            let message = crate::transcript_artifacts::read_transcript(
                &artifact_root.join(record.artifact.path.as_str()),
                &record.artifact.content_hash,
            )
            .map_err(|_| ())?;
            messages.push(message);
        }
        Ok(crate::transcript_artifacts::image_artifacts(&messages))
    })
    .await
    .map_err(|_| ())?
}

async fn load_run_artifacts_for_run(
    store_workers: Arc<crate::store_workers::StoreWorkerPool>,
    store: Arc<Mutex<Option<Store>>>,
    run: hull_core::RunId,
    artifact_root: PathBuf,
) -> Result<Vec<ArtifactRef>, ()> {
    let records = store_workers
        .call(store, move |store| {
            store.transcripts_for_run(run).map_err(RuntimeError::Store)
        })
        .await
        .map_err(|_| ())?;
    load_run_artifacts(artifact_root, records).await
}

fn store_error(error: &StoreError) -> ToolOutcome {
    if error.is_kind(&StoreError::StaleFence)
        || error.is_kind(&StoreError::WrongOwner)
        || error.is_kind(&StoreError::InvalidTransition)
        || error.is_kind(&StoreError::DecisionNotAuthorized)
    {
        return tool_error(
            "not_authorized",
            "This seat is no longer authorized to ask the user for this run.",
        );
    }
    if error.is_kind(&StoreError::CommandPayloadConflict)
        || error.is_kind(&StoreError::DecisionAlreadyExists)
    {
        return tool_error(
            "request_conflict",
            "This tool call conflicts with an existing Inbox request.",
        );
    }
    if error.is_kind(&StoreError::InvalidDecision)
        || error.is_kind(&StoreError::InvalidDecisionState)
    {
        return tool_error(
            "invalid_question",
            "The Inbox question is not valid for this project.",
        );
    }
    unknown_outcome()
}

fn unknown_outcome() -> ToolOutcome {
    tool_error(
        "outcome_unknown",
        "The Inbox outcome is unknown. Check the Inbox before retrying this ask.",
    )
}

fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests;
