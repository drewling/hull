use crate::runtime_error::RuntimeStoreFailure;
use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, ContentHash, DecisionHopState, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionRouteHop, DecisionState, DecisionUrgency, ProjectRelativePath,
    ReviewLink, Timestamp, ToolCall, ToolCallId, ToolOutcome, ToolSchema,
};
use hull_store::{CreateDecisionForRunInput, Store, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::{
    RuntimeError,
    tools::{
        RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, tool_error,
    },
};

mod triage;
pub(crate) use triage::{route_away_question, route_waiting_away_questions};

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
    store_workers: tokio_util::task::TaskTracker,
    changes: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
    schema: ToolSchema,
}

pub(super) fn tool_registration(
    store: Arc<Mutex<Option<Store>>>,
    store_workers: tokio_util::task::TaskTracker,
    changes: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
) -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "description": "Ask the user for a decision needed to continue this work. Creates an Inbox question and ends this turn; an answer can resume the work. Provide at least two distinct options and optional inert review references. This does not open a reference, deliver externally, or imply an answer.",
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
        changes,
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
        let changes = self.changes.clone();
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
            let Some(run_artifacts) = load_referenced_run_artifacts(
                store_workers.clone(),
                store.clone(),
                context.run.run,
                &arguments.references,
            )
            .await
            else {
                return Ok(tool_error(
                    "inbox_unavailable",
                    "Could not load the references for this Inbox question.",
                ));
            };
            let Ok(request) =
                build_decision_request(&context, call.id(), arguments, &run_artifacts)
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "The question or its supported references are invalid.",
                ));
            };
            let decision_id = request.id;
            let input = CreateDecisionForRunInput {
                source: context.decision_source(call.id()),
                actor: Actor::Seat(context.run.owner),
                owner: context.run.owner,
                request,
            };
            let run = context.run.run;
            let project = context.run.project();
            let attempt = context.attempt;
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            // Retain the worker until it exits so shutdown can drain it.
            let worker_cancellation = cancellation.clone();
            let result = crate::store_workers::call(&store_workers, store, move |store: Store| {
                if worker_cancellation.is_cancelled() {
                    return Err(RuntimeError::Provider(
                        hull_providers::ProviderError::Cancelled,
                    ));
                }
                let source_task = if project.is_some() {
                    store
                        .run_source_task(run, attempt, input.owner)
                        .map_err(RuntimeError::from_store)?
                } else {
                    None
                };
                let mut input = input;
                input.request.origin.task = source_task;
                store
                    .create_decision_for_run(input)
                    .map_err(RuntimeError::from_store)?;
                drop(changes.send(crate::RuntimeChange::Data {
                    project,
                    decision: Some(decision_id),
                }));
                Ok(())
            })
            .await;
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            match result {
                Ok(_receipt) => {
                    let text = serde_json::to_string(&json!({
                        "decision_id": decision_id,
                        "outcome": "recorded"
                    }))
                    .map_err(|_| ToolFailure)?;
                    Ok(crate::tools::tool_success(text))
                }
                Err(RuntimeError::Store(RuntimeStoreFailure(error))) => Ok(store_error(&error)),
                Err(RuntimeError::ShuttingDown) => Ok(tool_error(
                    "runtime_unavailable",
                    "The Inbox service is no longer available.",
                )),
                Err(_) => Ok(inbox_error()),
            }
        })
    }
}

async fn load_referenced_run_artifacts(
    store_workers: tokio_util::task::TaskTracker,
    store: Arc<Mutex<Option<Store>>>,
    run: hull_core::RunId,
    references: &[ReviewReferenceInput],
) -> Option<Vec<ArtifactRef>> {
    if !references
        .iter()
        .any(|reference| matches!(reference, ReviewReferenceInput::Artifact { .. }))
    {
        return Some(Vec::new());
    }
    let records = crate::store_workers::call(&store_workers, store, move |store| {
        store
            .transcripts_for_run(run)
            .map_err(RuntimeError::from_store)
    })
    .await
    .ok()?;
    let messages = records
        .into_iter()
        .map(|record| record.message)
        .collect::<Vec<_>>();
    Some(crate::transcript_artifacts::image_artifacts(&messages))
}

#[expect(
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
                    integrity_commitment: source.integrity_commitment.clone(),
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
    let created_at = Timestamp::from_uuid_v7(call_uuid).ok_or(())?;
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
        });
    }

    let (scope, task) = match context.run.target {
        hull_core::RunTarget::Host => (hull_core::DecisionScope::Host, None),
        hull_core::RunTarget::Project { project, task } => (
            hull_core::DecisionScope::Project(hull_core::Scope::of_project(project)),
            Some(task),
        ),
    };
    let seat = context.run.owner;
    let request = DecisionRequest {
        id: decision,
        revision: hull_core::DecisionRevision::FIRST,
        scope,
        created_at,
        origin: DecisionOrigin {
            task,
            requester: seat,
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

fn store_error(error: &StoreError) -> ToolOutcome {
    use StoreError::{Command, Decision, Run};
    use hull_store::DecisionErrorKind::{
        AlreadyExists, InvalidPayload, InvalidState, NotAuthorized,
    };
    let (code, message) = if error.is_kind(&StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
        || error.is_kind(&Run(hull_store::RunErrorKind::InvalidTransition))
        || error.is_kind(&Decision(NotAuthorized))
    {
        (
            "not_authorized",
            "This seat is no longer authorized to ask the user for this run.",
        )
    } else if error.is_kind(&Command(hull_store::CommandErrorKind::PayloadConflict))
        || error.is_kind(&Decision(AlreadyExists))
    {
        (
            "request_conflict",
            "This tool call conflicts with an existing Inbox request.",
        )
    } else if error.is_kind(&Decision(InvalidPayload)) || error.is_kind(&Decision(InvalidState)) {
        (
            "invalid_question",
            "The Inbox question is not valid for this project.",
        )
    } else {
        return inbox_error();
    };
    tool_error(code, message)
}

fn inbox_error() -> ToolOutcome {
    tool_error("inbox_unavailable", "The Inbox question failed.")
}
