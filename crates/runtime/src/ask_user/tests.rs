use super::*;
use hull_core::{
    ArtifactRef, AttemptId, AttemptRouteSnapshot, EffectId, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunContext, RunId, Scope, SeatId, SourceRevision,
    TaskId, ToolResult, WakeId,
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
            seat,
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
    let lead_fence = lead;
    let lead_run = RunId::new();
    let lead_revision = SourceRevision::new(
        ProjectRelativePath::new("lead-instructions.md").unwrap(),
        ContentHash::sha256(b"lead instructions"),
    );
    store
        .begin_run(RunContext::new(
            lead_run,
            lead_task,
            Scope::new(project, None, None).unwrap(),
            lead_fence,
            vec![lead_revision.clone()],
        ))
        .unwrap();
    let lead_attempt = AttemptId::new();
    store
        .start_attempt(
            lead_run,
            lead_attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: lead_revision,
                credential_ref: None,
            },
            None,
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
            owner: lead_fence,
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

    let fence = seat;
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
    store.begin_run(run.clone()).unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            run.run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: revision,
                credential_ref: None,
            },
            None,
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
    store.append_transcript(run.run, attempt, message).unwrap();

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
        .run_source_obligation(run.run, attempt, run.owner)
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
            actor: Actor::Seat(run.owner),
            owner: run.owner,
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
