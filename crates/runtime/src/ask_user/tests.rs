use super::*;
use hull_core::{
    ArtifactRef, AttemptId, AttemptRouteSnapshot, EffectId, Generation, Message, MessageId,
    ProjectId, ProjectRelativePath, QueueItemId, Role, RunContext, RunId, Scope, SeatId,
    SourceRevision, TaskId, Timestamp, ToolResult, WakeId,
};
use hull_store::{CreateProjectLeadWorkInput, CreateWorkInput};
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
fn authorized_run_fixture(directory: &TempDir) -> (Store, ProjectId, RunContext, AttemptId) {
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
    let lead_fence = store
        .acquire_owner(
            project,
            lead,
            "ask-user-replay-lead-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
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
    store
        .transition_attempt(
            CommandId::new(),
            lead_run,
            lead_attempt,
            hull_core::AttemptState::Completed,
            lead_fence,
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            lead_run,
            hull_core::RunState::Completed,
            lead_fence,
        )
        .unwrap();

    let fence = store
        .acquire_owner(
            project,
            seat,
            "ask-user-replay-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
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
    store.begin_run(CommandId::new(), run.clone()).unwrap();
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
        )
        .unwrap();
    (store, project, run, attempt)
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
        store_error(&StoreError::Poisoned),
        ToolOutcome::Error { code, .. } if code == "outcome_unknown"
    ));
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This integration regression exercises direct host-tool replay and canonical artifact authorization in one real flow."
)]
async fn ask_user_host_tool_replay_keeps_one_authorized_artifact_decision() {
    let directory = TempDir::new().unwrap();
    let (store, project, run, attempt) = authorized_run_fixture(&directory);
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
        ProjectRelativePath::new(format!("{project}/transcripts/{}-seed-0.json", run.run)).unwrap();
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
        .invoke(context.clone(), call.clone(), CancellationToken::new())
        .await
        .unwrap();
    let replay = tool
        .invoke(context, call, CancellationToken::new())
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
    assert_eq!(inbox.decisions[0].request.review_links.len(), 1);
    let [ReviewLink::Artifact { label, target }] =
        inbox.decisions[0].request.review_links.as_slice()
    else {
        panic!("the ask-user artifact link must remain an artifact link");
    };
    assert_eq!(label, "Output");
    assert_eq!(target.path.as_str(), "outputs/diagram.png");
    assert_eq!(target.content_hash, ContentHash::sha256(artifact_bytes));
    assert_eq!(target.media_type.as_deref(), Some("image/png"));
    assert!(matches!(
        store.run_source_obligation(run_id, AttemptId::new(), owner),
        Err(error) if error.is_kind(&StoreError::AttemptNotFound)
    ));
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "The regression seeds a run transcript and current decision, then exercises independent path and hash tampering through Runtime activation."
)]
async fn artifact_review_activation_rejects_tampered_run_path_and_hash() {
    let directory = TempDir::new().unwrap();
    let (store, project, run, attempt) = authorized_run_fixture(&directory);

    let canonical_a_path = ProjectRelativePath::new("outputs/canonical-a.png").unwrap();
    let canonical_b_path = ProjectRelativePath::new("outputs/canonical-b.png").unwrap();
    let tampered_path = ProjectRelativePath::new("outputs/not-in-transcript.png").unwrap();
    std::fs::create_dir_all(directory.path().join("outputs")).unwrap();
    std::fs::write(
        directory.path().join(canonical_a_path.as_str()),
        b"canonical a",
    )
    .unwrap();
    std::fs::write(
        directory.path().join(canonical_b_path.as_str()),
        b"canonical b",
    )
    .unwrap();
    std::fs::write(
        directory.path().join(tampered_path.as_str()),
        b"canonical b",
    )
    .unwrap();

    let canonical_a = ArtifactRef {
        path: canonical_a_path,
        content_hash: ContentHash::sha256(b"canonical a"),
        media_type: Some("image/png".to_owned()),
    };
    let canonical_b = ArtifactRef {
        path: canonical_b_path,
        content_hash: ContentHash::sha256(b"canonical b"),
        media_type: Some("image/png".to_owned()),
    };
    let message = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            ToolCallId::new(),
            Some(EffectId::new()),
            ToolOutcome::Success {
                content: vec![
                    ContentBlock::Image {
                        artifact: canonical_a.clone(),
                    },
                    ContentBlock::Image {
                        artifact: canonical_b.clone(),
                    },
                ],
            },
        ))],
    );
    let transcript_bytes = serde_json::to_vec(&message).unwrap();
    let transcript_path =
        ProjectRelativePath::new(format!("{project}/transcripts/{}-seed-0.json", run.run)).unwrap();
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
        )
        .unwrap();

    let call_id = ToolCallId::new();
    let arguments = serde_json::from_value::<AskUserArguments>(json!({
        "question": "Review these outputs?",
        "options": ["Review", "Skip"],
        "references": [
            {"kind": "artifact", "label": "Hash mismatch", "artifact": {
                "path": canonical_a.path.as_str(),
                "content_hash": canonical_a.content_hash.to_string()
            }},
            {"kind": "artifact", "label": "Path mismatch", "artifact": {
                "path": canonical_b.path.as_str(),
                "content_hash": canonical_b.content_hash.to_string()
            }}
        ]
    }))
    .unwrap();
    let mut request = build_decision_request(
        &ToolExecutionContext {
            run: run.clone(),
            attempt,
            effect: EffectId::new(),
        },
        call_id,
        arguments,
        &[canonical_a, canonical_b],
    )
    .unwrap();
    request.origin.obligation = store
        .run_source_obligation(
            run.run,
            attempt,
            OwnerFence::new(run.owner.seat, run.owner.generation),
        )
        .unwrap();

    let ReviewLink::Artifact { target, .. } = &mut request.review_links[0] else {
        panic!("the first reference must be an artifact");
    };
    target.content_hash = ContentHash::sha256(b"tampered hash");
    request.evidence[0] = target.clone();
    let ReviewLink::Artifact { target, .. } = &mut request.review_links[1] else {
        panic!("the second reference must be an artifact");
    };
    target.path = tampered_path;
    request.evidence[1] = target.clone();

    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::from_uuid(call_id.as_uuid()),
            run: run.run,
            attempt,
            actor: Actor::Seat(run.owner.seat),
            fence: OwnerFence::new(run.owner.seat, run.owner.generation),
            request: request.clone(),
        })
        .unwrap();

    let runtime = crate::Runtime::new(
        store,
        directory.path().to_path_buf(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let read_context = crate::DecisionReadContext::for_local_user(vec![project]).unwrap();
    for link in &request.review_links {
        assert!(matches!(
            runtime
                .authorized_review_link_activation(&read_context, project, request.id, link)
                .await
                .unwrap(),
            Some(crate::ReviewLinkActivation::Unavailable(
                crate::ReviewLinkUnavailableReason::CouldNotOpen
            ))
        ));
    }
}
