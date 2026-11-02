use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, BlockedWorkContext,
    CommandId, ContentHash, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, EventCursor, FileWriteConflictReason,
    FileWriteStatus, MissionId, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId,
    RunContext, RunId, RunState, RunStopReason, Scope, SeatId, SourceRevision, TaskId,
    TerminalReason, Timestamp, TokenUsage, UsageRecord, UsageRoute, UsageStatus, WakeId,
};
use hull_store::{
    CURRENT_SCHEMA_VERSION, CancelDecisionInput, CreateDecisionForRunInput, CreateTaskWithInput,
    CreateWorkInput, DecisionInboxFilter, GeneratePayloadHashV1, HumanControlLease,
    StopRunWithDecisionInput, Store, StoreError,
};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

#[test]
fn version_52_upgrade_preserves_pending_wake_intents() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Migration task".into(),
            outcome: "Preserve the pending wake".into(),
            done_condition: "The wake survives upgrade".into(),
            first_obligation: QueueItemId::new(),
            owner,
            source_revision: None,
        })
        .unwrap();
    let wake = WakeId::new();
    drop(store);
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES (?1,?2,?3,?4,'pending')",
            rusqlite::params![wake.to_string(), project.to_string(), task.to_string(), owner.to_string()],
        )
        .unwrap();
    drop(connection);

    let legacy = rusqlite::Connection::open(&database).unwrap();
    legacy
        .execute_batch(
            "ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=52;",
        )
        .unwrap();
    drop(legacy);

    let migrated = Store::open(&database).unwrap();
    let pending = migrated.pending_wakes(project).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, wake);
    assert_eq!(pending[0].task, task);
    assert_eq!(pending[0].target, owner);
    assert_eq!(pending[0].continuation_context, None);
    let verification = rusqlite::Connection::open(&database).unwrap();
    let version = verification
        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn version_53_upgrade_preserves_wake_continuation_context() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Migration task".into(),
            outcome: "Preserve the pending wake".into(),
            done_condition: "The wake survives upgrade".into(),
            first_obligation: QueueItemId::new(),
            owner,
            source_revision: None,
        })
        .unwrap();
    let wake = WakeId::new();
    let continuation_context = "preserve this exact continuation";
    let project_root = directory.path().join("migration-project");
    let (staged_command, root_identity, run, staged_path) =
        create_migration_pending_staged_write(&store, project, &project_root);
    drop(store);

    let legacy = rusqlite::Connection::open(&database).unwrap();
    legacy
        .execute(
            "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state,continuation_context)
             VALUES (?1,?2,?3,?4,'pending',?5)",
            rusqlite::params![
                wake.to_string(),
                project.to_string(),
                task.to_string(),
                owner.to_string(),
                continuation_context,
            ],
        )
        .unwrap();
    legacy
        .execute_batch(
            "DROP INDEX staged_writes_by_recovery_batch;
             ALTER TABLE staged_writes DROP COLUMN recovery_tool_round;
             ALTER TABLE staged_writes DROP COLUMN recovery_after_exists;
             ALTER TABLE staged_writes DROP COLUMN recovery_batch_size;
             ALTER TABLE staged_writes DROP COLUMN recovery_batch_id;
             PRAGMA user_version=53;",
        )
        .unwrap();
    drop(legacy);

    let migrated = Store::open(&database).unwrap();
    let pending = migrated.pending_wakes(project).unwrap();
    let preserved = pending
        .iter()
        .find(|candidate| candidate.id == wake)
        .expect("pending wake remains after upgrade");
    assert_eq!(
        preserved.continuation_context.as_deref(),
        Some(continuation_context)
    );
    assert_eq!(
        std::fs::read(
            project_root
                .join(".hull")
                .join("staging")
                .join(format!("{staged_command}.stage"))
        )
        .unwrap(),
        b"legacy after image"
    );
    drop(migrated);

    let verification = rusqlite::Connection::open(&database).unwrap();
    assert_preserved_pending_staged_write(
        &verification,
        staged_command,
        project,
        &root_identity,
        run,
        &staged_path,
    );
    let version = verification
        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

fn create_migration_pending_staged_write(
    store: &Store,
    project: ProjectId,
    project_root: &std::path::Path,
) -> (CommandId, String, RunId, ProjectRelativePath) {
    std::fs::create_dir_all(project_root).unwrap();
    std::fs::write(project_root.join("pending.txt"), b"legacy before image").unwrap();
    let run_owner = SeatId::new();
    let (fence, run, _attempt, operation) = start_attempt(store, project, run_owner);
    let staged_command = CommandId::new();
    let staged_path = ProjectRelativePath::new("pending.txt").unwrap();
    store
        .prepare_staged_write(
            staged_command,
            project_root,
            project,
            run,
            staged_path.clone(),
            Some(ContentHash::sha256(b"legacy before image")),
            b"legacy after image",
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let root_identity = std::fs::canonicalize(project_root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    drop(operation);
    (staged_command, root_identity, run, staged_path)
}

fn assert_preserved_pending_staged_write(
    connection: &rusqlite::Connection,
    command: CommandId,
    project: ProjectId,
    root_identity: &str,
    run: RunId,
    path: &ProjectRelativePath,
) {
    let preserved: (
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
    ) = connection
        .query_row(
            "SELECT project_id,root_identity,run_id,path,expected_hash,new_hash,state
             FROM staged_writes WHERE command_id=?1",
            [command.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(preserved.0, project.to_string());
    assert_eq!(preserved.1, root_identity);
    assert_eq!(preserved.2, run.to_string());
    assert_eq!(preserved.3, path.as_str());
    assert_eq!(
        preserved.4.as_deref(),
        Some(ContentHash::sha256(b"legacy before image").as_str())
    );
    assert_eq!(
        preserved.5,
        ContentHash::sha256(b"legacy after image").to_string()
    );
    assert_eq!(preserved.6, "pending");
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Replay project")
        .unwrap();
    project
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
    QueueItemId,
    OwnerFence,
    RunContext,
    hull_store::ProjectOperationPermit,
) {
    let task = TaskId::new();
    let source_item = QueueItemId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Replay task".into(),
            outcome: "Complete the replay task".into(),
            done_condition: "The task is complete".into(),
            first_obligation: source_item,
            owner,
            source_revision: None,
        })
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
    (task, source_item, fence, context, operation)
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
    let (fence, run, attempt, _, _, operation) = start_attempt_with_source(store, project, owner);
    (fence, run, attempt, operation)
}

fn start_attempt_with_source(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (
    OwnerFence,
    RunId,
    AttemptId,
    TaskId,
    QueueItemId,
    hull_store::ProjectOperationPermit,
) {
    let (task, source_item, fence, context, operation) = create_run(store, project, owner);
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
    (fence, run, attempt, task, source_item, operation)
}

fn run_decision_request(
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
    task: TaskId,
    source_item: QueueItemId,
) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(source_item),
            requester: owner,
            requester_generation: fence.generation,
        },
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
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
        question: "Which option should we use?".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Use the proposed option".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn start_attempt_with_existing_fence(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
) -> (
    RunId,
    AttemptId,
    TaskId,
    QueueItemId,
    hull_store::ProjectOperationPermit,
) {
    let task = TaskId::new();
    let source_item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Second replay task".into(),
            outcome: "Complete the second replay task".into(),
            done_condition: "The second task is complete".into(),
            first_obligation: source_item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let run = RunId::new();
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    store
        .begin_run(CommandId::new(), context.clone(), &operation.as_ref())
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
                source_revision: context.sources[0].clone(),
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (run, attempt, task, source_item, operation)
}

#[test]
fn task_input_creation_is_atomic_and_replay_binds_the_exact_artifact() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let command = CommandId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    let receipt = store
        .create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item,
            owner,
            input: input.clone(),
        })
        .unwrap();
    assert_eq!(
        store.task_execution_input(project, task).unwrap(),
        Some(input.clone())
    );
    assert_eq!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: command,
                project,
                task,
                title: "First line".into(),
                queue_item,
                owner,
                input: input.clone(),
            },)
            .unwrap(),
        receipt,
        "an exact command replay returns the original task and queue receipt"
    );

    let mut changed_input = input;
    changed_input.content_hash = ContentHash::sha256(b"changed prompt bytes");
    assert!(matches!(
        store.create_task_with_input(CreateTaskWithInput {
            command_id: command,
            project,
            task,
            title: "First line".into(),
            queue_item,
            owner,
            input: changed_input,
        },),
        Err(StoreError::CommandPayloadConflict)
    ));

    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert_eq!(
        reopened.task_execution_input(project, task).unwrap(),
        Some(ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
                .unwrap(),
            content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
            media_type: Some("application/json".into()),
        })
    );
}

#[test]
fn failed_task_input_creation_leaves_no_partial_task() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let occupied_queue_item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            TaskId::new(),
            "Existing task",
            occupied_queue_item,
            owner,
        )
        .unwrap();
    let task = TaskId::new();
    let input = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work-execution-inputs/{task}.json"))
            .unwrap(),
        content_hash: ContentHash::sha256(b"exact authored prompt bytes"),
        media_type: Some("application/json".into()),
    };

    assert!(
        store
            .create_task_with_input(CreateTaskWithInput {
                command_id: CommandId::new(),
                project,
                task,
                title: "Should roll back".into(),
                queue_item: occupied_queue_item,
                owner,
                input,
            },)
            .is_err()
    );
    assert!(matches!(
        store.task_execution_input(project, task),
        Err(StoreError::TaskNotFound)
    ));
}

fn loop_stop_input(
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
    run: RunId,
    attempt: AttemptId,
) -> StopRunWithDecisionInput {
    let now = Timestamp::now();
    StopRunWithDecisionInput {
        command_id: CommandId::new(),
        run,
        attempt,
        reason: RunStopReason::LoopDetected,
        fence,
        decision: DecisionRequest {
            id: DecisionId::new(),
            revision: DecisionRevision::FIRST,
            scope: Scope::new(project, None, None).unwrap(),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                obligation: None,
                requester: owner,
                requester_generation: fence.generation,
            },
            route: vec![DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Current,
            }],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Urgent,
            blocked: BlockedWorkContext {
                count: 0,
                items: Vec::new(),
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "The run stopped after repeating a blocked tool call. Acknowledging does not resume it.".to_owned(),
            response_options: vec![DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: "I reviewed this stop".to_owned(),
                constraints: Vec::new(),
                action: None,
            }],
            evidence: Vec::new(),
            proposal: None,
            review_links: Vec::new(),
        },
    }
}

#[test]
fn loop_stop_atomically_interrupts_run_and_replays_one_user_inbox_item() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, operation) = start_attempt(&store, project, owner);
    let input = loop_stop_input(project, owner, fence, run, attempt);
    let command_id = input.command_id;

    let mut mismatched_scope = input.clone();
    mismatched_scope.decision.scope = Scope::new(project, Some(MissionId::new()), None).unwrap();
    assert!(matches!(
        store.stop_run_with_decision(mismatched_scope, &operation.as_ref()),
        Err(StoreError::InvalidDecisionState)
    ));

    let first = store
        .stop_run_with_decision(input.clone(), &operation.as_ref())
        .unwrap();
    let replay = store
        .stop_run_with_decision(input.clone(), &operation.as_ref())
        .unwrap();
    assert_eq!(replay, first);

    let link = store
        .interrupted_run_for_decision(project, input.decision.id)
        .unwrap()
        .expect("the stop decision should resolve to its interrupted run");
    assert_eq!(link.run, run);
    assert_eq!(link.attempt, attempt);
    assert_eq!(link.reason, RunStopReason::LoopDetected);
    assert_eq!(link.command_id, command_id);
    assert_eq!(link.decision_created_cursor, first.last_cursor.unwrap());
    assert!(
        store
            .interrupted_run_for_decision(project, DecisionId::new())
            .unwrap()
            .is_none()
    );

    let snapshot = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(snapshot.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        snapshot.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, input.decision.id);
    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                &event.event,
                hull_core::DomainEvent::RunStopRecorded {
                    run: event_run,
                    reason: RunStopReason::LoopDetected,
                    ..
                } if *event_run == run
            ))
            .count(),
        1
    );
}

#[test]
fn loop_stop_lookup_rejects_mismatched_event_scope_and_correlation() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, operation) = start_attempt(&store, project, owner);
    let input = loop_stop_input(project, owner, fence, run, attempt);
    let receipt = store
        .stop_run_with_decision(input.clone(), &operation.as_ref())
        .unwrap();
    let decision_cursor = receipt.last_cursor.unwrap().get();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    let other_scope = Scope::new(project, Some(MissionId::new()), None).unwrap();

    for offset in [3, 2, 1] {
        let cursor = i64::try_from(decision_cursor - offset).unwrap();
        let original: String = connection
            .query_row(
                "SELECT payload FROM events WHERE cursor=?1",
                [cursor],
                |row| row.get(0),
            )
            .unwrap();
        let mut event: hull_core::EventEnvelope = serde_json::from_str(&original).unwrap();
        let original_scope = event.scope;
        event.scope = hull_core::JournalScope::Project(other_scope);
        connection
            .execute(
                "UPDATE events SET payload=?2 WHERE cursor=?1",
                rusqlite::params![cursor, serde_json::to_string(&event).unwrap()],
            )
            .unwrap();
        assert_eq!(
            store
                .interrupted_run_for_decision(project, input.decision.id)
                .unwrap(),
            None
        );

        event.scope = original_scope;
        event.correlation = CommandId::new();
        connection
            .execute(
                "UPDATE events SET payload=?2 WHERE cursor=?1",
                rusqlite::params![cursor, serde_json::to_string(&event).unwrap()],
            )
            .unwrap();
        assert_eq!(
            store
                .interrupted_run_for_decision(project, input.decision.id)
                .unwrap(),
            None
        );
        connection
            .execute(
                "UPDATE events SET payload=?2 WHERE cursor=?1",
                rusqlite::params![cursor, original],
            )
            .unwrap();
    }

    let context_json: String = connection
        .query_row(
            "SELECT context_json FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let mut context: RunContext = serde_json::from_str(&context_json).unwrap();
    context.scope = other_scope;
    connection
        .execute(
            "UPDATE runs SET context_json=?2 WHERE id=?1",
            rusqlite::params![run.to_string(), serde_json::to_string(&context).unwrap()],
        )
        .unwrap();
    assert_eq!(
        store
            .interrupted_run_for_decision(project, input.decision.id)
            .unwrap(),
        None
    );
}

#[test]
fn loop_stop_lookup_rejects_terminal_runs_and_newer_attempts() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, operation) = start_attempt(&store, project, owner);
    let input = loop_stop_input(project, owner, fence, run, attempt);
    store
        .stop_run_with_decision(input.clone(), &operation.as_ref())
        .unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE runs SET state='completed' WHERE id=?1",
            [run.to_string()],
        )
        .unwrap();
    assert_eq!(
        store
            .interrupted_run_for_decision(project, input.decision.id)
            .unwrap(),
        None
    );
    connection
        .execute(
            "UPDATE runs SET state='interrupted' WHERE id=?1",
            [run.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
         SELECT run_id,?2,'interrupted',route_json,owner_seat,owner_generation
         FROM attempts WHERE run_id=?1 AND attempt_id=?3",
            rusqlite::params![
                run.to_string(),
                AttemptId::new().to_string(),
                attempt.to_string()
            ],
        )
        .unwrap();
    assert_eq!(
        store
            .interrupted_run_for_decision(project, input.decision.id)
            .unwrap(),
        None
    );
}

#[test]
fn decision_retry_replays_after_a_later_stop_but_cannot_retry_that_stop() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, prior_attempt, operation) = start_attempt(&store, project, owner);
    let stop = loop_stop_input(project, owner, fence, run, prior_attempt);
    store
        .stop_run_with_decision(stop.clone(), &operation.as_ref())
        .unwrap();
    let pin = store
        .interrupted_run_for_decision(project, stop.decision.id)
        .unwrap()
        .unwrap();
    let route = store
        .generation_retry_snapshot(project, run, prior_attempt)
        .unwrap()
        .latest_attempt
        .unwrap()
        .route;
    release_owner(&store, project, fence, "replay-test-owner");
    let fence = store
        .acquire_owner(
            owner,
            "decision-retry",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let command = CommandId::new();
    let attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"explicit decision retry"));
    let receipt = store
        .admit_interrupted_generate_for_decision(
            command,
            &payload,
            &pin,
            attempt,
            &route,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let next_stop = loop_stop_input(project, owner, fence, run, attempt);
    store
        .stop_run_with_decision(next_stop, &operation.as_ref())
        .unwrap();

    assert_eq!(
        store
            .admit_interrupted_generate_for_decision(
                command,
                &payload,
                &pin,
                attempt,
                &route,
                fence,
                &operation.as_ref(),
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.admit_interrupted_generate_for_decision(
            CommandId::new(),
            &payload,
            &pin,
            AttemptId::new(),
            &route,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));
    let mut wrong_pin = pin.clone();
    wrong_pin.attempt = attempt;
    assert!(matches!(
        store.replay_generate_for_decision(command, &payload, &wrong_pin),
        Err(StoreError::CommandPayloadConflict)
    ));
    drop(operation);
    drop(store);
    let reopened = open_store(&directory);
    let replay = reopened
        .replay_generate_for_decision(command, &payload, &pin)
        .unwrap()
        .unwrap();
    assert_eq!(replay.receipt, receipt);
    assert_eq!(replay.attempt, attempt);
    assert_eq!(replay.context.run, run);
}

#[test]
fn concurrent_decision_retries_admit_only_one_new_attempt() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, prior, operation) = start_attempt(&store, project, owner);
    let stop = loop_stop_input(project, owner, fence, run, prior);
    store
        .stop_run_with_decision(stop.clone(), &operation.as_ref())
        .unwrap();
    let pin = store
        .interrupted_run_for_decision(project, stop.decision.id)
        .unwrap()
        .unwrap();
    let route = store
        .generation_retry_snapshot(project, run, prior)
        .unwrap()
        .latest_attempt
        .unwrap()
        .route;
    release_owner(&store, project, fence, "replay-test-owner");
    let fence = store
        .acquire_owner(
            owner,
            "concurrent-decision-retry",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let handles = (0..2)
            .map(|_| {
                let store = store.clone();
                let pin = pin.clone();
                let route = route.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    let permit = store.begin_project_operation(project).unwrap();
                    barrier.wait();
                    store.admit_interrupted_generate_for_decision(
                        CommandId::new(),
                        &GeneratePayloadHashV1(ContentHash::sha256(b"racing retry")),
                        &pin,
                        AttemptId::new(),
                        &route,
                        fence,
                        &permit.as_ref(),
                    )
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(StoreError::InvalidTransition)))
            .count(),
        1
    );
}

#[test]
fn run_bound_decision_replay_checks_authority_and_binds_command_to_attempt() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let command_id = CommandId::new();
    let input = CreateDecisionForRunInput {
        command_id,
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };

    let first = store
        .create_decision_for_run(input.clone(), &operation.as_ref())
        .unwrap();
    assert_eq!(
        store
            .create_decision_for_run(input.clone(), &operation.as_ref())
            .unwrap(),
        first,
        "an exact replay by the still-authorized attempt returns its receipt"
    );

    let (second_run, second_attempt, second_task, second_source, second_operation) =
        start_attempt_with_existing_fence(&store, project, owner, fence);
    let mut reused_call = input.clone();
    reused_call.run = second_run;
    reused_call.attempt = second_attempt;
    reused_call.request.origin.task = Some(second_task);
    reused_call.request.origin.obligation = Some(second_source);
    assert!(matches!(
        store.create_decision_for_run(reused_call, &second_operation.as_ref()),
        Err(StoreError::CommandPayloadConflict)
    ));

    release_owner(&store, project, fence, "replay-test-owner");
    store
        .acquire_owner(
            owner,
            "replacement-replay-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(
        store.create_decision_for_run(input, &operation.as_ref()),
        Err(StoreError::StaleFence)
    ));
}

#[test]
fn cancelling_run_bound_decision_unblocks_work_with_explicit_outcome() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, fence, task, source_item);
    let decision = request.id;
    store
        .create_decision_for_run(
            CreateDecisionForRunInput {
                command_id: CommandId::new(),
                run,
                attempt,
                actor: Actor::Seat(owner),
                fence,
                request,
            },
            &operation.as_ref(),
        )
        .unwrap();

    let blocked = store.work_snapshot(project, task, 10).unwrap();
    let source = blocked
        .obligations
        .iter()
        .find(|item| item.id == source_item)
        .unwrap();
    assert!(
        source
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| reason.contains(&decision.to_string()))
    );

    let cancel = CancelDecisionInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: hull_core::DecisionRevision::FIRST,
        actor: Actor::User,
        fence: None,
        reason: "Question withdrawn".to_owned(),
        continuation_wake: Some(WakeId::new()),
    };
    let receipt = store.cancel_decision(cancel.clone()).unwrap();
    assert_eq!(store.cancel_decision(cancel.clone()).unwrap(), receipt);

    let cancelled = store
        .get_decision(Actor::User, &[project], project, decision)
        .unwrap();
    assert_eq!(cancelled.snapshot.request.state, DecisionState::Cancelled);
    let settled = store.work_snapshot(project, task, 10).unwrap();
    let source = settled
        .obligations
        .iter()
        .find(|item| item.id == source_item)
        .unwrap();
    assert_eq!(source.blocked_reason, None);

    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(
        wakes
            .iter()
            .filter(|wake| Some(wake.id) == cancel.continuation_wake)
            .count(),
        1
    );
    let wake = wakes
        .iter()
        .find(|wake| Some(wake.id) == cancel.continuation_wake)
        .expect("cancellation should schedule one continuation");
    let context: serde_json::Value = serde_json::from_str(
        wake.continuation_context
            .as_deref()
            .expect("cancellation continuation should explain its outcome"),
    )
    .unwrap();
    assert_eq!(context["kind"], "cancelled");
    assert_eq!(context["question"], "Which option should we use?");
    assert_eq!(context["reason"], "Question withdrawn");
    assert_eq!(context["answer_supplied"], false);
    assert!(
        context["safe_next_step"]
            .as_str()
            .is_some_and(|instruction| instruction.contains("Do not infer an answer"))
    );
    assert!(receipt.first_cursor < receipt.last_cursor);
}

#[test]
fn run_bound_decision_validates_scope_before_receipt_replay() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };
    store
        .create_decision_for_run(input.clone(), &operation.as_ref())
        .unwrap();
    let mut mismatched_replay = input;
    mismatched_replay.request.scope = Scope::new(project, Some(MissionId::new()), None).unwrap();

    assert!(matches!(
        store.create_decision_for_run(mismatched_replay, &operation.as_ref()),
        Err(StoreError::InvalidDecisionState)
    ));
}

#[test]
fn run_bound_decision_creation_serializes_with_owner_takeover() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };
    let barrier = Arc::new(Barrier::new(3));

    let create_store = store.clone();
    let create_operation = operation.as_ref();
    let create_barrier = Arc::clone(&barrier);
    let create = std::thread::spawn(move || {
        create_barrier.wait();
        create_store.create_decision_for_run(input, &create_operation)
    });

    let takeover_store = store.clone();
    let takeover_operation = operation.as_ref();
    let takeover_barrier = Arc::clone(&barrier);
    let takeover = std::thread::spawn(move || {
        takeover_barrier.wait();
        takeover_store.release_owner(fence, "replay-test-owner", &takeover_operation)?;
        takeover_store.acquire_owner(
            owner,
            "racing-replacement-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &takeover_operation,
        )
    });

    barrier.wait();
    let create_result = create.join().unwrap();
    let takeover_fence = takeover.join().unwrap().unwrap().fence;
    assert!(takeover_fence.generation.get() > fence.generation.get());
    assert!(matches!(create_result, Ok(_) | Err(StoreError::StaleFence)));
}

#[test]
fn run_bound_decision_rejects_an_unrelated_same_scope_work_origin() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, _, _, operation) = start_attempt_with_source(&store, project, owner);
    let foreign_task = TaskId::new();
    let foreign_source = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task: foreign_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Unrelated same-scope task".into(),
            outcome: "Complete unrelated work".into(),
            done_condition: "The unrelated task is complete".into(),
            first_obligation: foreign_source,
            owner,
            source_revision: None,
        })
        .unwrap();
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, foreign_task, foreign_source),
    };

    assert!(matches!(
        store.create_decision_for_run(input, &operation.as_ref()),
        Err(StoreError::InvalidDecisionState)
    ));
}

#[test]
fn run_bound_decision_rejects_stale_control_after_takeover_and_handback() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };

    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            owner,
            0,
            Some(HumanControlLease {
                project,
                seat: owner,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            }),
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(
        store.create_decision_for_run(input.clone(), &operation.as_ref()),
        Err(StoreError::RevisionConflict)
    ));

    store
        .set_human_control_lease(
            CommandId::new(),
            project,
            owner,
            1,
            None,
            &operation.as_ref(),
        )
        .unwrap();
    let mut new_command = input.clone();
    new_command.command_id = CommandId::new();
    new_command.request.id = DecisionId::new();
    assert!(matches!(
        store.create_decision_for_run(new_command, &operation.as_ref()),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.create_decision_for_run(input, &operation.as_ref()),
        Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn run_bound_decision_creation_serializes_with_human_control_takeover() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (fence, run, attempt, task, source_item, operation) =
        start_attempt_with_source(&store, project, owner);
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        fence,
        request: run_decision_request(project, owner, fence, task, source_item),
    };
    let barrier = Arc::new(Barrier::new(3));

    let create_store = store.clone();
    let create_operation = operation.as_ref();
    let create_barrier = Arc::clone(&barrier);
    let create = std::thread::spawn(move || {
        create_barrier.wait();
        create_store.create_decision_for_run(input, &create_operation)
    });

    let takeover_store = store.clone();
    let takeover_operation = operation.as_ref();
    let takeover_barrier = Arc::clone(&barrier);
    let takeover = std::thread::spawn(move || {
        takeover_barrier.wait();
        takeover_store.set_human_control_lease(
            CommandId::new(),
            project,
            owner,
            0,
            Some(HumanControlLease {
                project,
                seat: owner,
                generation: fence.generation,
                control_revision: 1,
                expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            }),
            &takeover_operation,
        )
    });

    barrier.wait();
    let create_result = create.join().unwrap();
    takeover.join().unwrap().unwrap();
    assert!(matches!(
        create_result,
        Ok(_) | Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn schema_46_migration_adds_human_control_revision_to_existing_runs() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, _, context, operation) = create_run(&store, project, owner);
    let run = context.run;
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();
    drop(operation);
    drop(store);

    let legacy = rusqlite::Connection::open(&database).unwrap();
    legacy
        .execute_batch(
            "ALTER TABLE runs DROP COLUMN human_control_revision;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=46;",
        )
        .unwrap();
    drop(legacy);

    let migrated = Store::open(&database).unwrap();
    drop(migrated);
    let connection = rusqlite::Connection::open(&database).unwrap();
    let control_revision: i64 = connection
        .query_row(
            "SELECT human_control_revision FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(control_revision, 0);
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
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
            cache_read: Some(0),
            cache_write: Some(0),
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
    reason = "One transaction scenario verifies transcript receipts before and after owner release and handoff."
)]
fn transcript_sequence_is_unique_and_original_run_fence_survives_release_and_handoff() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (task, _source_item, original_fence, context, operation) =
        create_run(&store, project, owner);
    let run = context.run;
    store
        .begin_run(CommandId::new(), context, &operation.as_ref())
        .unwrap();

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
    release_owner(&store, project, original_fence, "replay-test-owner");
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
    let second_artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript-2.md").unwrap(),
        content_hash: ContentHash::sha256(b"late transcript after release"),
        media_type: Some("text/markdown".into()),
    };
    let second_receipt = store
        .commit_transcript(
            CommandId::new(),
            run,
            second_artifact.clone(),
            2,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(second_receipt.first_cursor > receipt.first_cursor);

    let reacquired_fence = store
        .acquire_owner(
            owner,
            "replacement-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    assert!(reacquired_fence.generation.get() > original_fence.generation.get());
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
            reacquired_fence,
        )
        .unwrap();
    let successor_fence = store
        .acquire_owner(
            successor_seat,
            "successor",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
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
    let third_artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript-3.md").unwrap(),
        content_hash: ContentHash::sha256(b"late transcript after handoff"),
        media_type: Some("text/markdown".into()),
    };
    let third_receipt = store
        .commit_transcript(
            CommandId::new(),
            run,
            third_artifact.clone(),
            3,
            original_fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(third_receipt.first_cursor > second_receipt.first_cursor);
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
    assert_eq!(store.transcripts_for_run(run).unwrap().len(), 3);
    drop(operation);
    drop(store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(
        reopened.transcripts_for_run(run).unwrap(),
        vec![
            hull_store::TranscriptRecord {
                run,
                sequence: 1,
                artifact,
            },
            hull_store::TranscriptRecord {
                run,
                sequence: 2,
                artifact: second_artifact,
            },
            hull_store::TranscriptRecord {
                run,
                sequence: 3,
                artifact: third_artifact,
            },
        ]
    );
    assert_eq!(
        reopened.events_after(project, EventCursor::ZERO, 100).unwrap().events.iter()
            .filter(|envelope| matches!(envelope.event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run))
            .count(),
        3,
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
    let (_, _source_item, fence, context, operation) = create_run(&store, project, owner);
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
