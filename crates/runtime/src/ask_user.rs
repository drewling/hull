use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, CommandId, ContentBlock, ContentHash, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionRouteHop, DecisionState, DecisionUrgency,
    OwnerFence, ProjectRelativePath, ReviewLink, Timestamp, ToolCall, ToolCallId, ToolOutcome,
    ToolSchema,
};
use hull_store::{CreateDecisionForRunInput, ProjectOperationRef, Store, StoreError};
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
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async {
            Ok(tool_error(
                "trusted_context_required",
                "This action requires an authorized project operation.",
            ))
        })
    }

    fn invoke_with_project_operation(
        &self,
        context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
        operation: ProjectOperationRef,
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
                operation.clone(),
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
            let operation_for_store = operation.clone();
            let result = tokio::select! {
                () = cancellation.cancelled() => {
                    return Ok(unknown_outcome());
                },
                result = store_workers.call_for_run(
                    store,
                    operation.clone(),
                    run,
                    move |store: Store| {
                        let source_obligation = store
                            .run_source_obligation(run, attempt, input.fence)
                            .map_err(RuntimeError::Store)?;
                        let mut input = input;
                        input.request.origin.obligation = source_obligation;
                        store
                            .create_decision_for_run(input, &operation_for_store)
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
    operation: ProjectOperationRef,
    run: hull_core::RunId,
    artifact_root: PathBuf,
) -> Result<Vec<ArtifactRef>, ()> {
    let records = store_workers
        .call_for_run(store, operation, run, move |store| {
            store.transcripts_for_run(run).map_err(RuntimeError::Store)
        })
        .await
        .map_err(|_| ())?;
    load_run_artifacts(artifact_root, records).await
}

fn store_error(error: &StoreError) -> ToolOutcome {
    if error.is_kind(&StoreError::StaleFence)
        || error.is_kind(&StoreError::WrongOwner)
        || error.is_kind(&StoreError::InvalidOperationPermit)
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
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, AttemptId, AttemptRouteSnapshot, EffectId, Generation, Message, MessageId,
        ProjectId, ProjectRelativePath, QueueItemId, Role, RunContext, RunId, Scope, SeatId,
        SourceRevision, TaskId, Timestamp, ToolResult, WakeId,
    };
    use hull_store::{CreateProjectLeadWorkInput, CreateTaskWithInput, CreateWorkInput};
    use serde_json::json;
    use tempfile::TempDir;

    fn context(_call_id: ToolCallId) -> ToolExecutionContext {
        let seat = SeatId::new();
        ToolExecutionContext {
            run: RunContext::new(
                RunId::new(),
                TaskId::new(),
                Scope::new(ProjectId::new(), None, None).unwrap(),
                OwnerFence::new(seat, Generation::new(1).unwrap()),
                vec![SourceRevision::new(
                    ProjectRelativePath::new("instructions.md").unwrap(),
                    ContentHash::sha256(b"pinned instructions"),
                )],
            ),
            attempt: AttemptId::new(),
            effect: EffectId::new(),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "The fixture establishes lead-authored work, its real worker obligation, and a fenced active attempt required by Store."
    )]
    fn authorized_run_fixture(
        directory: &TempDir,
        queue_less: bool,
    ) -> (
        Store,
        ProjectId,
        RunContext,
        AttemptId,
        hull_store::ProjectOperationPermit,
    ) {
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Ask-user replay")
            .unwrap();
        let lead = SeatId::new();
        let seat = SeatId::new();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        let lead_task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                lead_task,
                "Ask-user replay lead task",
                QueueItemId::new(),
                lead,
            )
            .unwrap();
        let lead_operation = store.begin_project_operation(project).unwrap();
        let lead_operation_ref = lead_operation.as_ref();
        let lead_fence = store
            .acquire_owner(
                lead,
                "ask-user-replay-lead-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &lead_operation_ref,
            )
            .unwrap()
            .fence;
        let lead_run = RunId::new();
        let lead_revision = SourceRevision::new(
            ProjectRelativePath::new("lead-instructions.md").unwrap(),
            ContentHash::sha256(b"lead instructions"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    lead_run,
                    lead_task,
                    Scope::new(project, None, None).unwrap(),
                    lead_fence,
                    vec![lead_revision.clone()],
                ),
                &lead_operation_ref,
            )
            .unwrap();
        let lead_attempt = AttemptId::new();
        store
            .start_attempt(
                CommandId::new(),
                lead_run,
                lead_attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: lead_revision,
                    credential_ref: None,
                },
                lead_fence,
                &lead_operation_ref,
            )
            .unwrap();

        let task = TaskId::new();
        let obligation = QueueItemId::new();
        let execution_input = ArtifactRef {
            path: ProjectRelativePath::new(format!(
                "{project}/work-execution-inputs/{task}/input.json"
            ))
            .unwrap(),
            content_hash: ContentHash::sha256(b"fixture input"),
            media_type: Some("application/json".into()),
        };
        if queue_less {
            store
                .create_task_with_input(CreateTaskWithInput {
                    command_id: CommandId::new(),
                    project,
                    task,
                    title: "Queue-less ask-user task".into(),
                    queue_item: None,
                    owner: seat,
                    input: execution_input,
                })
                .unwrap();
        } else {
            store
                .create_project_lead_work(&CreateProjectLeadWorkInput {
                    work: CreateWorkInput {
                        command_id: CommandId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        title: "Ask-user replay task".into(),
                        outcome: "Record the requested decision".into(),
                        done_condition: "The decision is in the Inbox".into(),
                        first_obligation: obligation,
                        owner: seat,
                        source_revision: None,
                    },
                    execution_input,
                    run: lead_run,
                    fence: lead_fence,
                    wake: WakeId::new(),
                })
                .unwrap();
        }
        lead_operation
            .bind_generation(lead_run, lead_attempt)
            .unwrap();
        store
            .transition_attempt(
                CommandId::new(),
                lead_run,
                lead_attempt,
                hull_core::AttemptState::Completed,
                lead_fence,
                &lead_operation_ref,
            )
            .unwrap();
        store
            .transition_run(
                CommandId::new(),
                lead_run,
                hull_core::RunState::Completed,
                lead_fence,
                &lead_operation_ref,
            )
            .unwrap();
        lead_operation.complete_generation(&store).unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let fence = store
            .acquire_owner(
                seat,
                "ask-user-replay-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation.as_ref(),
            )
            .unwrap()
            .fence;
        let run = RunContext::new(
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            fence,
            vec![SourceRevision::new(
                ProjectRelativePath::new("instructions.md").unwrap(),
                ContentHash::sha256(b"pinned instructions"),
            )],
        );
        let revision = run.sources[0].clone();
        store
            .begin_run(CommandId::new(), run.clone(), &operation.as_ref())
            .unwrap();
        let attempt = AttemptId::new();
        store
            .start_attempt(
                CommandId::new(),
                run.run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: revision,
                    credential_ref: None,
                },
                fence,
                &operation.as_ref(),
            )
            .unwrap();
        (store, project, run, attempt, operation)
    }

    #[test]
    fn ask_user_request_is_stable_and_keeps_run_artifact_links_ordered() {
        let call_id = ToolCallId::new();
        let context = context(call_id);
        let run_artifacts = vec![ArtifactRef {
            path: ProjectRelativePath::new("outputs/diagram.png").unwrap(),
            content_hash: ContentHash::sha256(b"canonical image bytes"),
            media_type: Some("image/png".to_owned()),
        }];
        let arguments = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Which change should be applied?",
            "options": ["Apply the patch", "Leave files unchanged"],
            "references": [
                {"kind": "url", "target": "https://example.test/review", "label": "Review"},
                {"kind": "artifact", "label": "Pinned instructions", "artifact": {
                    "path": "outputs/diagram.png",
                    "content_hash": ContentHash::sha256(b"canonical image bytes").to_string()
                }},
                {"kind": "project_file", "target": "docs/plan.md", "label": "Plan"}
            ]
        }))
        .unwrap();
        let first = build_decision_request(&context, call_id, arguments, &run_artifacts).unwrap();
        let replay_arguments = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Which change should be applied?",
            "options": ["Apply the patch", "Leave files unchanged"],
            "references": [
                {"kind": "url", "target": "https://example.test/review", "label": "Review"},
                {"kind": "artifact", "label": "Pinned instructions", "artifact": {
                    "path": "outputs/diagram.png",
                    "content_hash": ContentHash::sha256(b"canonical image bytes").to_string()
                }},
                {"kind": "project_file", "target": "docs/plan.md", "label": "Plan"}
            ]
        }))
        .unwrap();
        let replay =
            build_decision_request(&context, call_id, replay_arguments, &run_artifacts).unwrap();
        assert_eq!(first, replay);
        let trusted_artifact = ArtifactRef {
            path: ProjectRelativePath::new("outputs/diagram.png").unwrap(),
            content_hash: ContentHash::sha256(b"canonical image bytes"),
            media_type: Some("image/png".to_owned()),
        };
        assert_eq!(first.evidence, vec![trusted_artifact.clone()]);
        assert_eq!(first.review_links.len(), 3);
        assert!(matches!(
            &first.review_links[1],
            ReviewLink::Artifact { label, target }
                if label == "Pinned instructions" && target == &trusted_artifact
        ));
        assert!(matches!(
            first.review_links[2],
            ReviewLink::ProjectFile { .. }
        ));
        assert_eq!(first.id, DecisionId::from_uuid(call_id.as_uuid()));

        let changed = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Which change should be applied?",
            "options": ["Apply the patch", "Keep the current behavior"],
            "references": []
        }))
        .unwrap();
        assert_ne!(
            first,
            build_decision_request(&context, call_id, changed, &run_artifacts).unwrap(),
            "the stable replay identity must not make a changed request look identical"
        );
    }

    #[test]
    fn ask_user_rejects_unknown_fields_and_duplicate_or_malformed_references() {
        let unknown = json!({
            "question": "Choose?",
            "options": ["A", "B"],
            "references": [{
                "kind": "artifact",
                "label": "Untrusted metadata",
                "artifact": {
                    "path": "a.txt",
                    "content_hash": ContentHash::sha256(b"a").to_string(),
                    "media_type": "text/plain"
                }
            }]
        });
        assert!(serde_json::from_value::<AskUserArguments>(unknown).is_err());

        let duplicate = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Choose?",
            "options": ["A", "B"],
            "references": [
                {"kind": "project_file", "target": "docs/a.md", "label": "One"},
                {"kind": "artifact", "label": "Duplicate", "artifact": {
                    "path": "docs/a.md",
                    "content_hash": ContentHash::sha256(b"a").to_string()
                }}
            ]
        }))
        .unwrap();
        assert!(
            build_decision_request(
                &context(ToolCallId::new()),
                ToolCallId::new(),
                duplicate,
                &[]
            )
            .is_err()
        );

        let unpinned_artifact = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Choose?",
            "options": ["A", "B"],
            "references": [{"kind": "artifact", "label": "Unpinned", "artifact": {
                "path": "instructions.md",
                "content_hash": ContentHash::sha256(b"model supplied hash").to_string()
            }}]
        }))
        .unwrap();
        assert!(
            build_decision_request(
                &context(ToolCallId::new()),
                ToolCallId::new(),
                unpinned_artifact,
                &[],
            )
            .is_err()
        );

        let invalid_url = serde_json::from_value::<AskUserArguments>(json!({
            "question": "Choose?",
            "options": ["A", "B"],
            "references": [{"kind": "url", "target": "file:///etc/passwd", "label": "Local"}]
        }))
        .unwrap();
        assert!(
            build_decision_request(
                &context(ToolCallId::new()),
                ToolCallId::new(),
                invalid_url,
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn ask_user_tool_schema_accepts_only_supported_reference_shapes() {
        let registration = tool_registration(
            Arc::new(Mutex::new(None)),
            Arc::new(crate::store_workers::StoreWorkerPool::new(1)),
            PathBuf::new(),
        )
        .unwrap();
        let crate::tools::ToolBackend::Host(tool) = registration.backend else {
            panic!("ask-user registration must be a Runtime-owned host tool");
        };
        let schema = &tool.schema().schema;
        assert!(crate::tool_schema::supported_host_tool_schema(schema));
        assert!(crate::tool_schema::tool_arguments_match(
            schema,
            &json!({
                "question": "Choose?",
                "options": ["A", "B"],
                "references": [{"kind": "project_file", "target": "docs/a.md", "label": "Plan"}]
            })
        ));
        assert!(crate::tool_schema::tool_arguments_match(
            schema,
            &json!({
                "question": "Choose?",
                "options": ["A", "B"],
                "references": [{"kind": "artifact", "label": "Instructions", "artifact": {
                    "path": "instructions.md",
                    "content_hash": ContentHash::sha256(b"pinned instructions").to_string()
                }}]
            })
        ));
        assert!(!crate::tool_schema::tool_arguments_match(
            schema,
            &json!({
                "question": "Choose?",
                "options": ["A", "B"],
                "references": [{"kind": "artifact", "label": "Invalid", "artifact": {
                    "path": "a.txt",
                    "content_hash": ContentHash::sha256(b"a").to_string(),
                    "unexpected": true
                }}]
            })
        ));
    }

    #[test]
    fn ask_user_unclassified_store_failures_do_not_claim_the_decision_was_not_recorded() {
        assert!(matches!(
            store_error(&StoreError::RecoveryRequired),
            ToolOutcome::Error { code, .. } if code == "outcome_unknown"
        ));
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This integration regression exercises ask-user dispatch, canonical artifact authorization, and tamper rejection as one real flow."
    )]
    async fn trusted_ask_user_host_tool_replay_records_one_inbox_decision() {
        let directory = TempDir::new().unwrap();
        let (store, project, run, attempt, operation) = authorized_run_fixture(&directory, false);
        let artifact_bytes = b"canonical image bytes";
        let artifact_path = ProjectRelativePath::new("outputs/diagram.png").unwrap();
        std::fs::create_dir_all(directory.path().join("outputs")).unwrap();
        std::fs::write(
            directory.path().join(artifact_path.as_str()),
            artifact_bytes,
        )
        .unwrap();
        let image_artifact = ArtifactRef {
            path: artifact_path,
            content_hash: ContentHash::sha256(artifact_bytes),
            media_type: Some("image/png".to_owned()),
        };
        let message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                ToolCallId::new(),
                Some(EffectId::new()),
                ToolOutcome::Success {
                    content: vec![ContentBlock::Image {
                        artifact: image_artifact.clone(),
                    }],
                },
            ))],
        );
        let transcript_bytes = serde_json::to_vec(&message).unwrap();
        let transcript_path =
            ProjectRelativePath::new(format!("{project}/transcripts/{}-seed-0.json", run.run))
                .unwrap();
        std::fs::create_dir_all(directory.path().join(format!("{project}/transcripts"))).unwrap();
        std::fs::write(
            directory.path().join(transcript_path.as_str()),
            &transcript_bytes,
        )
        .unwrap();
        store
            .commit_transcript(
                CommandId::new(),
                run.run,
                ArtifactRef {
                    path: transcript_path,
                    content_hash: ContentHash::sha256(&transcript_bytes),
                    media_type: Some("application/json".to_owned()),
                },
                0,
                run.owner,
                &operation.as_ref(),
            )
            .unwrap();

        let shared_store = Arc::new(Mutex::new(Some(store.clone())));
        let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
        let registration =
            tool_registration(shared_store, workers, directory.path().to_path_buf()).unwrap();
        let crate::tools::ToolBackend::Host(tool) = registration.backend else {
            panic!("ask-user registration must be a Runtime-owned host tool");
        };
        let call_id = ToolCallId::new();
        let call = ToolCall::new(
            call_id,
            TOOL_NAME,
            json!({
                "question":"Which change?",
                "options":["Apply", "Decline"],
                "references":[{"kind":"artifact", "label":"Output", "artifact":{
                    "path": image_artifact.path,
                    "content_hash": image_artifact.content_hash
                }}]
            }),
        )
        .unwrap();
        let run_id = run.run;
        let owner = run.owner;
        let context = ToolExecutionContext {
            run,
            attempt,
            effect: EffectId::new(),
        };
        let first = tool
            .invoke_with_project_operation(
                context.clone(),
                call.clone(),
                CancellationToken::new(),
                operation.as_ref(),
            )
            .await
            .unwrap();
        let replay = tool
            .invoke_with_project_operation(
                context,
                call,
                CancellationToken::new(),
                operation.as_ref(),
            )
            .await
            .unwrap();
        let decision_id = |outcome| match outcome {
            ToolOutcome::Success { content } => {
                let ContentBlock::Text { text } = &content[0] else {
                    panic!("ask-user result must be JSON text");
                };
                serde_json::from_str::<serde_json::Value>(text).unwrap()["decision_id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
            other => panic!("expected recorded ask, got {other:?}"),
        };
        assert_eq!(decision_id(first), decision_id(replay));
        let inbox = store
            .decision_inbox_page(
                Actor::User,
                &[project],
                hull_store::DecisionInboxFilter::WaitingOnYou,
                None,
                10,
            )
            .unwrap();
        assert_eq!(inbox.decisions.len(), 1);
        assert_eq!(inbox.decisions[0].source_run, Some(run_id));
        let artifact_link = inbox.decisions[0].request.review_links[0].clone();
        let runtime = crate::Runtime::new(
            store.clone(),
            directory.path().to_path_buf(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let read_context = crate::DecisionReadContext::for_local_user(vec![project]).unwrap();
        assert!(matches!(
            runtime
                .authorized_review_link_activation(
                    &read_context,
                    project,
                    inbox.decisions[0].request.id,
                    &artifact_link,
                )
                .await
                .unwrap(),
            Some(crate::ReviewLinkActivation::FilePreview { content, media_type: Some(media_type), .. })
                if content == artifact_bytes && media_type == "image/png"
        ));
        let ReviewLink::Artifact { label, target } = &artifact_link else {
            panic!("the ask-user artifact link must remain an artifact link");
        };
        let tampered_link = ReviewLink::Artifact {
            label: label.clone(),
            target: ArtifactRef {
                path: target.path.clone(),
                content_hash: ContentHash::sha256(b"tampered selector"),
                media_type: target.media_type.clone(),
            },
        };
        assert!(
            runtime
                .authorized_review_link_activation(
                    &read_context,
                    project,
                    inbox.decisions[0].request.id,
                    &tampered_link,
                )
                .await
                .unwrap()
                .is_none()
        );
        std::fs::write(
            directory.path().join("outputs/diagram.png"),
            b"changed bytes",
        )
        .unwrap();
        assert!(
            runtime
                .authorized_review_link_activation(
                    &read_context,
                    project,
                    inbox.decisions[0].request.id,
                    &artifact_link,
                )
                .await
                .unwrap()
                .is_none()
        );
        let source_obligation = store
            .run_source_obligation(run_id, attempt, owner)
            .unwrap()
            .unwrap();
        assert_eq!(
            inbox.decisions[0].request.origin.obligation,
            Some(source_obligation),
            "the Inbox decision must retain the source obligation verified for this attempt"
        );
        let work = store
            .work_snapshot(project, inbox.decisions[0].request.origin.task.unwrap(), 10)
            .unwrap();
        let source = work
            .obligations
            .iter()
            .find(|item| item.id == source_obligation)
            .unwrap();
        assert!(
            source.blocked_reason.as_deref().is_some_and(|reason| {
                reason.contains(&inbox.decisions[0].request.id.to_string())
            })
        );
        let question = &inbox.decisions[0].request;
        let wake = WakeId::new();
        store
            .answer_decision(hull_store::AnswerDecisionInput {
                answer: hull_core::DecisionAnswer {
                    decision: question.id,
                    expected_revision: question.revision,
                    command: CommandId::new(),
                    actor: Actor::User,
                    origin: hull_core::AnswerOrigin::Manual,
                    selected_option: question.response_options[0].id,
                    payload: hull_core::DecisionResponsePayload::Choose {
                        value: hull_core::DecisionValue::Text("Apply".to_owned()),
                    },
                    proposal: None,
                    model_proposal: None,
                    note: None,
                },
                fence: None,
                continuation_wake: Some(wake),
            })
            .unwrap();
        let wakes = store.pending_wakes(project).unwrap();
        let continuation_wakes = wakes
            .iter()
            .filter(|pending| pending.id == wake)
            .collect::<Vec<_>>();
        assert_eq!(
            continuation_wakes.len(),
            1,
            "one answer creates one continuation wake"
        );
        let answer_context = continuation_wakes[0]
            .continuation_context
            .as_deref()
            .unwrap();
        assert!(answer_context.contains("Which change?"));
        assert!(answer_context.contains("Apply"));
        assert!(matches!(
            store.run_source_obligation(run_id, AttemptId::new(), owner),
            Err(error) if error.is_kind(&StoreError::AttemptNotFound)
        ));
    }

    #[tokio::test]
    async fn ask_user_records_inbox_decision_for_queue_less_seat_send() {
        let directory = TempDir::new().unwrap();
        let (store, project, run, attempt, operation) = authorized_run_fixture(&directory, true);
        let shared_store = Arc::new(Mutex::new(Some(store.clone())));
        let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
        let registration =
            tool_registration(shared_store, workers, directory.path().to_path_buf()).unwrap();
        let crate::tools::ToolBackend::Host(tool) = registration.backend else {
            panic!("ask-user registration must be a Runtime-owned host tool");
        };
        let call = ToolCall::new(
            ToolCallId::new(),
            TOOL_NAME,
            json!({"question":"Blue or green?", "options":["Blue", "Green"]}),
        )
        .unwrap();
        let run_id = run.run;
        let task_id = run.task;
        let outcome = tool
            .invoke_with_project_operation(
                ToolExecutionContext {
                    run,
                    attempt,
                    effect: EffectId::new(),
                },
                call,
                CancellationToken::new(),
                operation.as_ref(),
            )
            .await
            .unwrap();
        assert!(matches!(outcome, ToolOutcome::Success { .. }));

        let inbox = store
            .decision_inbox_page(
                Actor::User,
                &[project],
                hull_store::DecisionInboxFilter::WaitingOnYou,
                None,
                10,
            )
            .unwrap();
        assert_eq!(inbox.decisions.len(), 1);
        assert_eq!(inbox.decisions[0].source_run, Some(run_id));
        assert_eq!(inbox.decisions[0].request.origin.task, Some(task_id));
        assert_eq!(inbox.decisions[0].request.origin.obligation, None);
        assert!(inbox.decisions[0].blocker_pin.is_none());
    }
}
