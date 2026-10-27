use hull_core::{
    ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash,
    EventCursor, FileWriteConflictReason, FileWriteStatus, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, TerminalReason, Timestamp, TokenUsage, UsageRecord, UsageRoute, UsageStatus,
};
use hull_store::{GeneratePayloadHashV1, OwnerLease, Store, StoreError};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Replay project")
        .unwrap();
    project
}

fn acquire_owner(store: &Store, project: ProjectId, owner: SeatId, holder: &str) -> OwnerLease {
    super::ensure_test_seat(store, project, owner).unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let lease = store
        .acquire_owner(
            owner,
            holder,
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap();
    operation.complete_without_generation(store).unwrap();
    lease
}

fn release_owner(store: &Store, project: ProjectId, fence: OwnerFence, holder: &str) {
    let operation = store.begin_project_operation(project).unwrap();
    store
        .release_owner(fence, holder, &operation.as_ref())
        .unwrap();
    operation.complete_without_generation(store).unwrap();
}

fn create_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (
    TaskId,
    OwnerFence,
    RunContext,
    hull_store::ProjectOperationPermit,
) {
    let task = TaskId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Replay task",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            owner,
            "replay-test-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    (task, fence, context, operation)
}

fn start_attempt(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (
    OwnerFence,
    RunId,
    AttemptId,
    hull_store::ProjectOperationPermit,
) {
    let (_, fence, context, operation) = create_run(store, project, owner);
    let run = context.run;
    let revision = context.sources[0].clone();
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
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
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (fence, run, attempt, operation)
}

fn usage(project: ProjectId, owner: SeatId, run: RunId, attempt: AttemptId) -> UsageRecord {
    UsageRecord {
        report_key: "response-1".into(),
        run,
        attempt,
        scope: Scope::new(project, None, None).unwrap(),
        seat: owner,
        route: UsageRoute {
            provider: "fixture".into(),
            model: "fixture-model".into(),
            price_catalog_revision: Some("catalog-1".into()),
        },
        tokens: Some(TokenUsage {
            input: 9,
            output: 4,
            cache_read: 0,
            cache_write: 0,
            cache_write_details: None,
        }),
        cost: None,
        status: UsageStatus::Estimated,
        terminal_reason: TerminalReason::Completed,
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario checks concurrent replay, durable finalization, and the next owner generation."
)]
fn generate_admission_replay_is_atomic_and_does_not_advance_owner_generation() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let task = TaskId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Generate admission",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let command = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"canonical generate v1"));
    let scope = Scope::new(project, None, None).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route source"),
    );
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60));
    let barrier = Arc::new(Barrier::new(3));
    let operation = store.begin_project_operation(project).unwrap();
    let operation_ref = operation.as_ref();

    let spawn_admission = |store: Store, barrier: Arc<Barrier>| {
        let scope = scope.clone();
        let source = source.clone();
        let payload = payload.clone();
        let operation_ref = operation_ref.clone();
        std::thread::spawn(move || {
            barrier.wait();
            store.admit_generate(
                command,
                &payload,
                run,
                attempt,
                task,
                &scope,
                vec![source],
                owner,
                "runtime-generate",
                expires_at,
                &operation_ref,
            )
        })
    };
    let first_worker = spawn_admission(store.clone(), barrier.clone());
    let second_worker = spawn_admission(store.clone(), barrier.clone());
    barrier.wait();
    let first = first_worker.join().unwrap().unwrap();
    let second = second_worker.join().unwrap().unwrap();

    assert_ne!(first.newly_admitted, second.newly_admitted);
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.context, second.context);
    let cursor_after_admission = store.snapshot(project).unwrap().cursor;
    let duplicate = store
        .admit_generate(
            command,
            &payload,
            run,
            attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source.clone()],
            owner,
            "runtime-generate",
            expires_at,
            &operation_ref,
        )
        .unwrap();
    assert!(!duplicate.newly_admitted);
    assert_eq!(duplicate.receipt, first.receipt);
    assert_eq!(duplicate.context.owner, first.context.owner);
    assert_eq!(
        store.snapshot(project).unwrap().cursor,
        cursor_after_admission
    );

    operation.bind_generation(run, attempt).unwrap();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: source.clone(),
                credential_ref: None,
            },
            first.context.owner,
            &operation_ref,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Failed,
            first.context.owner,
            &operation_ref,
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Failed,
            first.context.owner,
            &operation_ref,
        )
        .unwrap();
    operation.complete_generation(&store).unwrap();
    release_owner(&store, project, first.context.owner, "runtime-generate");

    let next_operation = store.begin_project_operation(project).unwrap();
    let next = store
        .admit_generate(
            CommandId::new(),
            &GeneratePayloadHashV1(ContentHash::sha256(b"next generate v1")),
            RunId::new(),
            AttemptId::new(),
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source],
            owner,
            "runtime-next",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &next_operation.as_ref(),
        )
        .unwrap();
    assert!(next.newly_admitted);
    assert!(next.context.owner.generation.get() > first.context.owner.generation.get());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario verifies usage upgrades, idempotent replay, and attempt-fence authority together."
)]
fn usage_deduplicates_and_upgrades_report_revision_after_takeover() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (old_fence, run, attempt, operation) = start_attempt(&store, project, owner);
    let initial = usage(project, owner, run, attempt);
    let first = store
        .record_usage(
            CommandId::new(),
            initial.clone(),
            old_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(first.first_cursor.is_some());

    release_owner(&store, project, old_fence, "replay-test-owner");
    let new_fence = acquire_owner(&store, project, owner, "replacement").fence;
    assert!(new_fence.generation.get() > old_fence.generation.get());

    let mut unknown = initial.clone();
    unknown.report_key = "unknown-1".into();
    unknown.tokens = None;
    unknown.status = UsageStatus::Unknown;
    let unknown_receipt = store
        .record_usage(
            CommandId::new(),
            unknown.clone(),
            old_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(unknown_receipt.first_cursor.is_some());
    assert!(
        store
            .record_usage(
                CommandId::new(),
                unknown.clone(),
                old_fence,
                &operation.as_ref()
            )
            .unwrap()
            .first_cursor
            .is_none()
    );
    unknown.status = UsageStatus::Estimated;
    let upgraded_unknown = store
        .record_usage(
            CommandId::new(),
            unknown.clone(),
            old_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(upgraded_unknown.first_cursor.is_some());

    let mut reported = initial.clone();
    reported.status = UsageStatus::ProviderReported;
    reported.tokens = Some(TokenUsage {
        input: 10,
        output: 5,
        cache_read: 1,
        cache_write: 0,
        cache_write_details: None,
    });
    let reported_receipt = store
        .record_usage(
            CommandId::new(),
            reported.clone(),
            old_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(reported_receipt.first_cursor.is_some());
    assert!(matches!(
        store.record_usage(CommandId::new(), reported, new_fence, &operation.as_ref(),),
        Err(StoreError::WrongOwner)
    ));

    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let revisions = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, revision }
                if usage.report_key == "unknown-1" =>
            {
                Some(*revision)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(revisions, [1, 2]);
    let revisions = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, revision }
                if usage.report_key == "response-1" =>
            {
                Some(*revision)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(revisions, [1, 2]);
}

#[test]
fn run_reporting_writers_validate_project_before_replaying_receipts() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let foreign_project = create_project(&store);
    let run_project = create_project(&store);
    let foreign_operation = store.begin_project_operation(foreign_project).unwrap();
    let owner = SeatId::new();
    let (fence, run, attempt, operation) = start_attempt(&store, run_project, owner);

    let usage_command = CommandId::new();
    let usage = usage(run_project, owner, run, attempt);
    store
        .record_usage(usage_command, usage.clone(), fence, &operation.as_ref())
        .unwrap();
    assert!(matches!(
        store.record_usage(usage_command, usage, fence, &foreign_operation.as_ref(),),
        Err(StoreError::InvalidOperationPermit)
    ));

    let transcript_command = CommandId::new();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript/0.json").unwrap(),
        content_hash: ContentHash::sha256(b"transcript"),
        media_type: Some("application/json".into()),
    };
    store
        .commit_transcript(
            transcript_command,
            run,
            artifact.clone(),
            0,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(
        store.commit_transcript(
            transcript_command,
            run,
            artifact,
            0,
            fence,
            &foreign_operation.as_ref(),
        ),
        Err(StoreError::InvalidOperationPermit)
    ));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario verifies transcript sequence, fence handoff, replay, and cursor behavior together."
)]
fn transcript_sequence_is_unique_and_original_run_fence_survives_terminal_handoff() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (task, original_fence, context, operation) = create_run(&store, project, owner);
    let run = context.run;
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    let source = store.snapshot(project).unwrap().tasks[0].queue_items[0].id;
    let successor_seat = SeatId::new();
    super::ensure_test_seat(&store, project, successor_seat).unwrap();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            successor_seat,
            original_fence,
        )
        .unwrap();
    let successor_fence = store
        .acquire_owner(
            store.snapshot(project).unwrap().tasks[0].queue_items[1].owner,
            "successor",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;

    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript.md").unwrap(),
        content_hash: ContentHash::sha256(b"transcript bytes"),
        media_type: Some("text/markdown".into()),
    };
    let command = CommandId::new();
    let receipt = store
        .commit_transcript(
            command,
            run,
            artifact.clone(),
            1,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    assert!(matches!(
        store.commit_transcript(
            CommandId::new(),
            run,
            artifact.clone(),
            1,
            successor_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert_eq!(
        store
            .commit_transcript(
                command,
                run,
                artifact.clone(),
                1,
                original_fence,
                &operation.as_ref(),
            )
            .unwrap(),
        receipt
    );
    let identical_new_command = store
        .commit_transcript(
            CommandId::new(),
            run,
            artifact.clone(),
            1,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(identical_new_command.first_cursor.is_none());
    let before_conflict = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.commit_transcript(
            CommandId::new(),
            run,
            ArtifactRef {
                path: ProjectRelativePath::new("different.md").unwrap(),
                content_hash: ContentHash::sha256(b"different"),
                media_type: None
            },
            1,
            original_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(store.snapshot(project).unwrap().cursor, before_conflict);
    assert_eq!(store.transcripts_for_run(run).unwrap().len(), 1);
    drop(operation);
    drop(store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(reopened.transcripts_for_run(run).unwrap().len(), 1);
    assert_eq!(
        reopened.events_after(project, EventCursor::ZERO, 100).unwrap().events.iter()
            .filter(|envelope| matches!(envelope.event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run))
            .count(),
        1,
    );
}

#[test]
fn staged_write_conflict_settlement_records_observed_human_edit_once() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let target = root.join("checkpoint.md");
    std::fs::write(&target, b"before").unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context, operation) = create_run(&store, project, owner);
    let run = context.run;
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();
    let command = CommandId::new();
    store
        .prepare_staged_write(
            command,
            &root,
            project,
            run,
            ProjectRelativePath::new("checkpoint.md").unwrap(),
            Some(ContentHash::sha256(b"before")),
            b"agent version",
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    std::fs::write(&target, b"human edit").unwrap();

    let first = store
        .install_staged_write(&root, command, fence, &operation.as_ref())
        .unwrap();
    assert_eq!(first.status, FileWriteStatus::Conflict);
    assert_eq!(
        first.conflict_reason,
        Some(FileWriteConflictReason::TargetChanged)
    );
    assert_eq!(
        first.observed_hash,
        Some(ContentHash::sha256(b"human edit"))
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"human edit");
    assert_eq!(
        store
            .install_staged_write(&root, command, fence, &operation.as_ref())
            .unwrap(),
        first
    );
    assert_eq!(store.events_after(project, EventCursor::ZERO, 100).unwrap().events.iter()
        .filter(|envelope| matches!(envelope.event, hull_core::DomainEvent::FileWriteSettled { command: id, status: FileWriteStatus::Conflict, .. } if id == command)).count(), 1);
}
