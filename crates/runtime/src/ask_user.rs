use crate::runtime_error::RuntimeStoreFailure;
use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, ContentHash, DecisionId, DecisionOption,
    DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionState, DecisionUrgency, ProjectRelativePath, ReviewLink, Timestamp, ToolCall,
    ToolCallId, ToolOutcome, ToolSchema,
};
use hull_store::{CreateDecisionForRunInput, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::{
    RuntimeError,
    tools::{
        RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, tool_error,
    },
};

mod triage;
pub(crate) mod withdraw;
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
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    references: Vec<ReviewReferenceInput>,
    #[serde(default)]
    about_seat: Option<hull_core::SeatId>,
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
    schema: ToolSchema,
}

pub(super) fn tool_registration() -> Result<ToolRegistration, RuntimeError> {
    let schema_value = json!({
        "type": "object",
        "description": "Ask the user for a decision or missing fact needed to continue this work. Creates an Inbox question and ends this turn; an answer can resume the work. Ask every decision that needs the user here, including one a teammate hands you, never as text in your reply. Ask one question per turn: calls after it in the same batch are not run. If you settle it another way, withdraw it with withdraw_question. Options are optional; omit them when the user needs to write a fact. This does not open a reference, deliver externally, or imply an answer.",
        "properties": {
            "question": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_QUESTION_BYTES,
                "description": "Lead with one short question in plain language. Put essential consequences or a recommendation in a separate paragraph. Skip the work log and implementation details."
            },
            "options": {
                "type": "array",
                "description": "Optional short, distinct actions. Name the outcome and any material tradeoff. Omit option numbers.",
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
            },
            "about_seat": {
                "type": "string",
                "description": "ID of a seat, only when the answer stops mattering once that seat is removed. The question is then withdrawn with the seat."
            }
        },
        "required": ["question"],
        "additionalProperties": false
    });
    let schema_hash = ContentHash::sha256(
        &serde_json::to_vec(&schema_value).map_err(|_| RuntimeError::InvalidToolRegistration)?,
    );
    Ok(ToolRegistration::new(Arc::new(AskUserTool {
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
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            let arguments: AskUserArguments = match serde_path_to_error::deserialize(
                call.arguments(),
            ) {
                Ok(arguments) => arguments,
                Err(error) => {
                    let path = error.path().to_string();
                    let message = match path.as_str() {
                        "question" => "question must be a string.",
                        "options" => "options must be an array of strings.",
                        "references" => {
                            "references must use supported URL, project-file or artifact fields."
                        }
                        _ if path.starts_with("options[") => "each option must be a string.",
                        _ if path.starts_with("references[") => {
                            "each reference must use a supported kind and fields."
                        }
                        _ => "ask_user arguments contain an unsupported field or value type.",
                    };
                    return Ok(tool_error("invalid_arguments", message));
                }
            };
            let Some(run_artifacts) = load_referenced_run_artifacts(
                &context.runtime,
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
            let about_seat = arguments.about_seat;
            let request =
                match build_decision_request(&context, call.id(), arguments, &run_artifacts) {
                    Ok(request) => request,
                    Err(message) => return Ok(tool_error("invalid_arguments", message)),
                };
            let decision_id = request.id;
            let input = CreateDecisionForRunInput {
                source: context.decision_source(call.id()),
                actor: Actor::Seat(context.run.owner),
                owner: context.run.owner,
                request,
                about_seat,
            };
            let run = context.run.run;
            let project = context.run.project();
            let attempt = context.attempt;
            let changes = context.runtime.inner.changes.clone();
            let result = context
                .runtime
                .cancellable_store_call(&cancellation, move |store| {
                    let source_task = if project.is_some() {
                        store.run_source_task(run, attempt, input.owner)?
                    } else {
                        None
                    };
                    let mut input = input;
                    input.request.origin.task = source_task;
                    store.create_decision_for_run(input)?;
                    drop(changes.send(crate::RuntimeChange::Data {
                        project,
                        decision: Some(decision_id),
                    }));
                    Ok(())
                })
                .await;
            match result {
                Ok(None) => Ok(ToolOutcome::Cancelled),
                Ok(Some(())) => {
                    let text = serde_json::to_string(&json!({
                        "decision_id": decision_id,
                        "outcome": "recorded"
                    }))
                    .map_err(|_| ToolFailure)?;
                    context
                        .effect
                        .get_or_init(|| crate::tools::TurnEffect::Asked(decision_id));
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
    runtime: &crate::Runtime,
    run: hull_core::RunId,
    references: &[ReviewReferenceInput],
) -> Option<Vec<ArtifactRef>> {
    if !references
        .iter()
        .any(|reference| matches!(reference, ReviewReferenceInput::Artifact { .. }))
    {
        return Some(Vec::new());
    }
    runtime
        .store_call(move |store| {
            let mut artifacts = Vec::new();
            store.visit_run_messages(run, |message| {
                crate::transcript_artifacts::push_image_artifacts(&message, &mut artifacts);
            })?;
            Ok(artifacts)
        })
        .await
        .ok()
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
) -> Result<DecisionRequest, &'static str> {
    if arguments.question.trim().is_empty() {
        return Err("The question must not be blank.");
    }
    if arguments.question.len() > MAX_QUESTION_BYTES {
        return Err("The question must be at most 4096 bytes.");
    }
    if arguments
        .question
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r'))
    {
        return Err("Question text may contain line breaks, but no other control characters.");
    }
    if arguments.options.len() > MAX_OPTIONS {
        return Err("A question may have at most 8 answer options.");
    }
    if arguments
        .options
        .iter()
        .any(|option| option.trim().is_empty())
    {
        return Err("Option labels must not be blank.");
    }
    if arguments
        .options
        .iter()
        .any(|option| option.len() > MAX_OPTION_LABEL_BYTES)
    {
        return Err("Option labels must be at most 256 bytes.");
    }
    if arguments
        .options
        .iter()
        .any(|option| option.chars().any(char::is_control))
    {
        return Err("Option labels must not contain control characters.");
    }
    if arguments.references.len() > MAX_REFERENCES {
        return Err("A question may have at most 8 references.");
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
                if context.run.project().is_none() {
                    return Err("project_file references require a project-scoped run.");
                }
                let target = ProjectRelativePath::new(target)
                    .map_err(|_| "project_file target must be a valid project-relative path.")?;
                if !referenced_paths.insert(target.as_str().to_owned()) {
                    return Err("review references must not repeat a target.");
                }
                review_links.push(ReviewLink::ProjectFile { target, label });
            }
            ReviewReferenceInput::Artifact { label, artifact } => {
                if !referenced_paths.insert(artifact.path.as_str().to_owned()) {
                    return Err("review references must not repeat a target.");
                }
                let source = run_artifacts
                    .iter()
                    .find(|source| {
                        source.path == artifact.path && source.content_hash == artifact.content_hash
                    })
                    .ok_or("artifact reference must match an image from this run.")?;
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
    let created_at = Timestamp::from_uuid_v7(call_uuid)
        .ok_or("The ask_user call ID cannot provide a decision timestamp.")?;
    let decision = DecisionId::from_uuid(call_uuid);
    let mut response_options = Vec::with_capacity(arguments.options.len());
    for (index, label) in arguments.options.into_iter().enumerate() {
        let mut option_key = b"project.ask_user.option.v1:".to_vec();
        option_key.extend_from_slice(
            &u32::try_from(index)
                .map_err(|_| "The option list is too large to record.")?
                .to_be_bytes(),
        );
        response_options.push(DecisionOption {
            id: DecisionOptionId::from_uuid(uuid::Uuid::new_v5(&call_uuid, &option_key)),
            response: DecisionResponseKind::Choose,
            label,
            constraints: Vec::new(),
        });
    }

    let (scope, task) = match context.run.target {
        hull_core::RunTarget::Host => (hull_core::DecisionScope::Host, None),
        // The store narrows this to the source task's mission.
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
    request.validate().map_err(|_| {
        "Review references must be unique valid HTTP(S) links, project paths, or images attached to this run."
    })?;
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
    } else if error.is_kind(&StoreError::Team(hull_store::TeamErrorKind::SeatNotFound)) {
        (
            "invalid_arguments",
            "about_seat must be the ID of a seat on this team.",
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
