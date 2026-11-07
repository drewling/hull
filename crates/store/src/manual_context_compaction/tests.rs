use super::*;
use hull_core::{
    ArtifactRef, AttemptRouteSnapshot, AttemptState, ProjectRelativePath, QueueItemId, RunContext,
    RunState, SourceRevision, TaskId,
};
use tempfile::TempDir;

struct CompletedSource {
    _directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: OwnerFence,
}

#[allow(clippy::too_many_lines)]
fn completed_source() -> CompletedSource {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "Manual compaction")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Source work",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let owner = store
        .acquire_owner(
            project,
            seat,
            "manual-compaction-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                owner,
                vec![revision.clone()],
            ),
        )
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: revision,
                credential_ref: None,
            },
            owner,
        )
        .unwrap();
    store
        .commit_transcript(
            CommandId::new(),
            run,
            ArtifactRef {
                path: ProjectRelativePath::new("transcript/one.json").unwrap(),
                content_hash: ContentHash::sha256(b"transcript one"),
                media_type: Some("application/json".to_owned()),
            },
            0,
            owner,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            owner,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Completed, owner)
        .unwrap();
    CompletedSource {
        _directory: directory,
        store,
        project,
        seat,
        task,
        run,
        attempt,
        owner,
    }
}

fn manual_request(source: &CompletedSource) -> ManualContextCheckpointRequest {
    let now = Timestamp::from_utc(chrono::Utc::now());
    let captured = source
        .store
        .manual_context_checkpoint_source(source.project, source.seat, source.owner, now)
        .unwrap();
    let intent = ManualContextCheckpointIntent {
        command_id: CommandId::new(),
        project: source.project,
        seat: source.seat,
        stable_request_fingerprint: ContentHash::sha256(b"user summary instruction"),
    };
    ManualContextCheckpointRequest::from_source_snapshot(
        &captured,
        ManualContextCheckpointRequestInput {
            intent,
            owner: source.owner,
            expected_revision: 0,
            expected_parent: None,
            covered_message_count: 1,
            covered_through: Some(MessageId::new()),
            source_prefix_hash: ContentHash::sha256(b"covered transcript prefix"),
            format_version: 1,
            summary_version: 1,
            now,
        },
    )
    .unwrap()
}

#[test]
fn manual_checkpoint_preflights_then_replays_receipt_before_rechecking_owner() {
    let source = completed_source();
    let mut request = manual_request(&source);
    let intent = request.intent();
    assert_eq!(
        source
            .store
            .lookup_manual_context_checkpoint_receipt(&intent)
            .unwrap(),
        None
    );
    assert_eq!(
        source
            .store
            .preflight_manual_context_checkpoint(&request)
            .unwrap(),
        None
    );
    let receipt = source
        .store
        .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
            request: request.clone(),
            checkpoint_hash: ContentHash::sha256(b"summary artifact"),
        })
        .unwrap();
    assert_eq!(receipt.revision, 1);
    assert_eq!(receipt.source_run, source.run);
    assert_eq!(receipt.source_attempt, source.attempt);
    assert_eq!(
        source
            .store
            .with_connection(|connection| {
                connection
                    .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .map_err(StoreError::from)
            })
            .unwrap(),
        0
    );
    assert_eq!(
        source
            .store
            .manual_context_checkpoint_admissions(source.project, source.seat)
            .unwrap(),
        vec![receipt.clone()]
    );

    request.owner.generation = Generation::new(99).unwrap();
    request.source_event_cursor = EventCursor::new(request.source_event_cursor.get() + 1);
    assert_eq!(
        source
            .store
            .lookup_manual_context_checkpoint_receipt(&intent)
            .unwrap(),
        Some(receipt.clone()),
        "stable receipt replays before validating changed source or owner fields"
    );
    let mut changed_intent = intent;
    changed_intent.stable_request_fingerprint = ContentHash::sha256(b"different user instruction");
    assert!(matches!(
        source
            .store
            .lookup_manual_context_checkpoint_receipt(&changed_intent),
        Err(StoreError::CommandPayloadConflict)
    ));
    let events = source
        .store
        .events_after(source.project, EventCursor::new(0), 100)
        .unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| matches!(
                event.event,
                DomainEvent::ContextCheckpointManuallyAdmitted { .. }
            ))
            .count(),
        1
    );
}

#[test]
fn manual_checkpoint_admission_appends_summary_transcript_atomically() {
    let source = completed_source();
    let request = manual_request(&source);
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript/manual-summary.json").unwrap(),
        content_hash: ContentHash::sha256(b"summary artifact"),
        media_type: Some("application/json".to_owned()),
    };
    let checkpoint_hash = ContentHash::sha256(b"checkpoint artifact");
    let admission = AdmitManualContextCheckpointInput {
        request: request.clone(),
        checkpoint_hash: checkpoint_hash.clone(),
    };
    let summary = ManualContextCheckpointTranscriptSummary {
        command_id: CommandId::new(),
        artifact: artifact.clone(),
        sequence: 1,
    };
    let receipt = source
        .store
        .admit_manual_context_checkpoint_with_summary(admission, summary)
        .unwrap();

    assert_eq!(receipt.revision, 1);
    let transcripts = source.store.transcripts_for_run(source.run).unwrap();
    assert_eq!(transcripts.len(), 2);
    assert_eq!(transcripts[1].sequence, 1);
    assert_eq!(transcripts[1].artifact, artifact);

    let invalid_source = completed_source();
    let invalid = invalid_source
        .store
        .admit_manual_context_checkpoint_with_summary(
            AdmitManualContextCheckpointInput {
                request: manual_request(&invalid_source),
                checkpoint_hash: ContentHash::sha256(b"rejected checkpoint"),
            },
            ManualContextCheckpointTranscriptSummary {
                command_id: CommandId::new(),
                artifact: ArtifactRef {
                    path: ProjectRelativePath::new("transcript/rejected-summary.json").unwrap(),
                    content_hash: ContentHash::sha256(b"rejected summary"),
                    media_type: Some("application/json".to_owned()),
                },
                sequence: 99,
            },
        );
    assert!(matches!(invalid, Err(StoreError::RevisionConflict)));
    assert_eq!(
        invalid_source
            .store
            .transcripts_for_run(invalid_source.run)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        invalid_source
            .store
            .manual_context_checkpoint_admissions(invalid_source.project, invalid_source.seat)
            .unwrap(),
        Vec::new()
    );
    let events = invalid_source
        .store
        .events_after(invalid_source.project, EventCursor::new(0), 100)
        .unwrap();
    assert!(!events.events.iter().any(|event| matches!(
        event.event,
        DomainEvent::ContextCheckpointManuallyAdmitted { .. }
    )));
}

#[test]
fn manual_checkpoint_rechecks_source_snapshot_after_preflight() {
    let source = completed_source();
    let request = manual_request(&source);
    assert_eq!(
        source
            .store
            .preflight_manual_context_checkpoint(&request)
            .unwrap(),
        None
    );

    source
        .store
        .commit_transcript(
            CommandId::new(),
            source.run,
            ArtifactRef {
                path: ProjectRelativePath::new("transcript/two.json").unwrap(),
                content_hash: ContentHash::sha256(b"transcript two"),
                media_type: Some("application/json".to_owned()),
            },
            1,
            source.owner,
        )
        .unwrap();

    assert!(matches!(
        source
            .store
            .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                request,
                checkpoint_hash: ContentHash::sha256(b"stale summary"),
            },),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        source
            .store
            .manual_context_checkpoint_admissions(source.project, source.seat)
            .unwrap(),
        Vec::<ManualContextCheckpointAdmission>::new()
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn completed_intervening_run_invalidates_manual_checkpoint_preflight() {
    let source = completed_source();
    let mut request = manual_request(&source);
    assert_eq!(
        source
            .store
            .preflight_manual_context_checkpoint(&request)
            .unwrap(),
        None
    );

    let revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    source
        .store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                source.task,
                Scope::new(source.project, None, None).unwrap(),
                source.owner,
                vec![revision.clone()],
            ),
        )
        .unwrap();
    let attempt = AttemptId::new();
    source
        .store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: revision,
                credential_ref: None,
            },
            source.owner,
        )
        .unwrap();
    source
        .store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            source.owner,
        )
        .unwrap();
    source
        .store
        .transition_run(CommandId::new(), run, RunState::Completed, source.owner)
        .unwrap();

    assert!(matches!(
        source
            .store
            .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                request: request.clone(),
                checkpoint_hash: ContentHash::sha256(b"stale summary"),
            },),
        Err(StoreError::RevisionConflict)
    ));

    // Reproduce the old caller behavior: take the new cursor after the source snapshot.
    request.source_event_cursor = source
        .store
        .seat_view_snapshot(source.project, 1)
        .unwrap()
        .cursor;
    assert!(matches!(
        source
            .store
            .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                request,
                checkpoint_hash: ContentHash::sha256(b"stale summary"),
            },),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn manual_checkpoint_scope_is_validated_before_receipt_replay() {
    let source = completed_source();
    let request = manual_request(&source);
    let receipt = source
        .store
        .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
            request: request.clone(),
            checkpoint_hash: ContentHash::sha256(b"summary artifact"),
        })
        .unwrap();
    let other_project = ProjectId::new();
    let other_seat = SeatId::new();
    source
        .store
        .create_project(CommandId::new(), other_project, "Other project")
        .unwrap();
    source
        .store
        .create_seat(
            CommandId::new(),
            other_project,
            other_seat,
            "Other",
            "worker",
        )
        .unwrap();
    let mut foreign_scope = request.intent();
    foreign_scope.seat = other_seat;
    let replay = source
        .store
        .lookup_manual_context_checkpoint_receipt(&foreign_scope);
    assert!(
        matches!(replay, Err(StoreError::SeatNotFound)),
        "{replay:?}"
    );
    assert_eq!(
        source
            .store
            .lookup_manual_context_checkpoint_receipt(&request.intent())
            .unwrap(),
        Some(receipt)
    );
}
