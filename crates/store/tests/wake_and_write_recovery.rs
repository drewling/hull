use hull_core::{
    CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext,
    RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_store::{
    CURRENT_SCHEMA_VERSION, LifecyclePreconditions, SeatLifecycleState, Store, StoreError,
    WakeFailure, WakeState, WakeStopReason,
};
use rusqlite::Connection;
use std::io::Cursor;
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Wake recovery project")
        .unwrap();
    project
}

fn create_task(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "follow-up task",
            queue_item,
            owner,
        )
        .unwrap();
    (task, queue_item)
}

fn acquire(store: &Store, project: ProjectId, seat: SeatId, holder: &str) -> OwnerFence {
    super::test_acquire_owner(
        store,
        project,
        seat,
        holder,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence
}

fn source_revision() -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new("settings.json").unwrap(),
        ContentHash::sha256(b"settings"),
    )
}

fn prepare_staged_write(
    store: &Store,
    root: &std::path::Path,
    project: ProjectId,
    task: TaskId,
    fence: OwnerFence,
    path: &str,
    bytes: &[u8],
) -> (RunId, CommandId) {
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision()],
            ),
        )
        .unwrap();
    let command = CommandId::new();
    store
        .prepare_staged_write_from_reader(
            command,
            root,
            project,
            run,
            ProjectRelativePath::new(path).unwrap(),
            None,
            Cursor::new(bytes),
            fence,
        )
        .unwrap();
    (run, command)
}

fn downgrade_staged_writes_to_v55(database: &std::path::Path, source_command: CommandId) {
    let connection = Connection::open(database).unwrap();
    connection
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
             BEGIN EXCLUSIVE;
             ALTER TABLE staged_writes RENAME TO staged_writes_v56_fixture;
             DROP INDEX IF EXISTS staged_writes_by_project_state;
             DROP INDEX IF EXISTS staged_writes_by_batch_member;
             CREATE TABLE staged_writes(
                 command_id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 root_identity TEXT NOT NULL,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 path TEXT NOT NULL,
                 expected_hash TEXT,
                 new_hash TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('pending','settled')),
                 status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
                 observed_hash TEXT,
                 conflict_reason TEXT CHECK(conflict_reason IN ('target_changed','post_install_hash_mismatch','project_root_changed','source_revision_changed')),
                 undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
                 source_entity_kind TEXT CHECK(source_entity_kind IS NULL OR source_entity_kind='seat'),
                 source_entity_id TEXT,
                 FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id),
                 CHECK((source_entity_kind IS NULL AND source_entity_id IS NULL) OR (source_entity_kind='seat' AND source_entity_id IS NOT NULL))
             );
             INSERT INTO staged_writes(
                 rowid,command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,status,
                 observed_hash,conflict_reason,undo_unavailable_round_id,source_entity_kind,source_entity_id
             )
             SELECT rowid,command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,status,
                    observed_hash,conflict_reason,undo_unavailable_round_id,source_entity_kind,source_entity_id
               FROM staged_writes_v56_fixture;
             DROP TABLE staged_writes_v56_fixture;
             CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
             PRAGMA user_version=55;
             COMMIT;
             PRAGMA foreign_keys=ON;",
        )
        .unwrap();
    connection
        .execute(
            "UPDATE staged_writes SET source_entity_kind='seat',source_entity_id='legacy-seat'
              WHERE command_id=?1",
            [source_command.to_string()],
        )
        .unwrap();
}

type PendingLegacyFields = (
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One reopened-store scenario verifies legacy rows and reconciliation together."
)]
fn opening_v55_store_preserves_and_reconciles_pending_staged_write() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(project_root.join("notes")).unwrap();
    let project;
    let seat = SeatId::new();
    let fence;
    let pending_command = CommandId::new();
    let settled_command = CommandId::new();
    let pending_path = ProjectRelativePath::new("notes/pending.md").unwrap();
    let large_before_image = vec![b'x'; 8 * 1024 * 1024 + 1];
    std::fs::write(
        project_root.join(pending_path.as_str()),
        &large_before_image,
    )
    .unwrap();
    let pending_bytes = b"installed after v55 migration";
    let settled_bytes = b"already settled before v55 migration";
    let pending_hash;
    let undo_round_id;

    {
        let store = open_store(&directory);
        project = create_project(&store);
        let (task, _) = create_task(&store, project, seat);
        fence = acquire(&store, project, seat, "v55-migration-owner");
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision()],
                ),
            )
            .unwrap();

        store
            .prepare_staged_write(
                settled_command,
                &project_root,
                project,
                run,
                ProjectRelativePath::new("notes/settled.md").unwrap(),
                None,
                settled_bytes,
                fence,
            )
            .unwrap();
        assert_eq!(
            store
                .reconcile_staged_writes_for_project(&project_root, project, 10)
                .unwrap()
                .len(),
            1
        );

        let capture = store
            .capture_project_mutation_before(
                &project_root,
                project,
                run,
                seat,
                7,
                &pending_path,
                fence,
            )
            .unwrap();
        assert!(capture.undo_unavailable_on_install);
        pending_hash = capture.observed_hash.unwrap();
        store
            .prepare_staged_write_for_mutation_round(
                pending_command,
                &project_root,
                project,
                run,
                pending_path.clone(),
                Some(pending_hash.clone()),
                pending_bytes,
                fence,
                7,
            )
            .unwrap();

        let connection = Connection::open(&database).unwrap();
        undo_round_id = connection
            .query_row(
                "SELECT undo_unavailable_round_id FROM staged_writes WHERE command_id=?1",
                [pending_command.to_string()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
    }

    downgrade_staged_writes_to_v55(&database, settled_command);
    let migrated = Store::open(&database).unwrap();
    assert_eq!(
        migrated
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .iter()
            .map(|write| write.command_id)
            .collect::<Vec<_>>(),
        vec![pending_command]
    );

    let migrated_connection = Connection::open(&database).unwrap();
    let version: i64 = migrated_connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    let pending_legacy_fields: PendingLegacyFields = migrated_connection
        .query_row(
            "SELECT state,root_identity,path,expected_hash,undo_unavailable_round_id,
                    source_entity_kind,source_entity_id
               FROM staged_writes WHERE command_id=?1",
            [pending_command.to_string()],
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
    assert_eq!(pending_legacy_fields.0, "pending");
    assert_eq!(
        pending_legacy_fields.1,
        project_root
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    );
    assert_eq!(pending_legacy_fields.2, pending_path.as_str());
    assert_eq!(
        pending_legacy_fields.3.as_deref(),
        Some(pending_hash.as_str())
    );
    assert_eq!(pending_legacy_fields.4, Some(undo_round_id));
    assert_eq!(pending_legacy_fields.5, None);
    assert_eq!(pending_legacy_fields.6, None);

    let settled_legacy_fields: (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = migrated_connection
        .query_row(
            "SELECT state,status,observed_hash,source_entity_kind,source_entity_id
               FROM staged_writes WHERE command_id=?1",
            [settled_command.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(settled_legacy_fields.0, "settled");
    assert_eq!(settled_legacy_fields.1.as_deref(), Some("installed"));
    assert_eq!(
        settled_legacy_fields.2.as_deref(),
        Some(ContentHash::sha256(settled_bytes).as_str())
    );
    assert_eq!(settled_legacy_fields.3.as_deref(), Some("seat"));
    assert_eq!(settled_legacy_fields.4.as_deref(), Some("legacy-seat"));

    let fresh_database = directory.path().join("fresh-v56.sqlite3");
    let fresh = Store::open(&fresh_database).unwrap();
    drop(fresh);
    let fresh_connection = Connection::open(&fresh_database).unwrap();
    let staged_write_schema = |connection: &Connection| -> Vec<(String, String)> {
        let mut statement = connection
            .prepare(
                "SELECT type,name,sql FROM sqlite_master
                  WHERE name IN ('staged_writes','staged_writes_by_project_state','staged_writes_by_batch_member')
                  ORDER BY type,name",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .map(|(kind, name, sql)| (format!("{kind}:{name}"), sql.unwrap_or_default()))
            .collect()
    };
    assert_eq!(
        staged_write_schema(&migrated_connection),
        staged_write_schema(&fresh_connection)
    );
    drop(migrated_connection);
    drop(fresh_connection);

    migrated
        .release_owner_during_recovery(project, fence, "v55-migration-owner")
        .unwrap();
    let replacement = migrated
        .acquire_owner_during_recovery(
            project,
            seat,
            "v55-migration-replacement",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    assert_ne!(replacement, fence);
    let reconciled = migrated
        .reconcile_staged_writes_for_project(&project_root, project, 10)
        .unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0].command_id, pending_command);
    assert_eq!(
        std::fs::read(project_root.join(pending_path.as_str())).unwrap(),
        pending_bytes
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One reopen scenario verifies stopped-wake history and exact command replay."
)]
fn stopped_wake_preserves_history_and_exact_replay_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project;
    let wake;
    let stop_command = CommandId::new();
    let receipt;
    {
        let store = Store::open(&database).unwrap();
        project = create_project(&store);
        let source_owner = SeatId::new();
        let target_owner = SeatId::new();
        let (task, source) = create_task(&store, project, source_owner);
        let fence = acquire(&store, project, source_owner, "stop-wake-test");
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                QueueItemId::new(),
                source_owner,
                target_owner,
                fence,
            )
            .unwrap();
        wake = store.pending_wakes(project).unwrap()[0].id;
        super::test_defer_wake(
            &store,
            CommandId::new(),
            project,
            wake,
            0,
            Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::minutes(1)),
            WakeFailure::Transient,
        )
        .unwrap();
        assert_eq!(
            store
                .pending_wakes_due(project, Timestamp::now(), 10)
                .unwrap()
                .len(),
            1,
            "the wake must be due before stop filtering is tested"
        );
        receipt = super::test_stop_wake(
            &store,
            stop_command,
            project,
            wake,
            1,
            WakeStopReason::AttemptsExhausted,
        )
        .unwrap();
        assert_eq!(store.pending_wakes(project).unwrap().len(), 0);
        assert_eq!(
            store
                .pending_wakes_due(project, Timestamp::now(), 10)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(store.startup_snapshot(project, 100).unwrap().wakes.len(), 0);
        assert!(matches!(
            super::test_claim_wake(
                &store,
                CommandId::new(),
                project,
                wake,
                "stopped-wake-claim",
                Timestamp::now(),
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
            ),
            Err(StoreError::WakeNotEligible)
        ));
    }

    let reopened = Store::open(database).unwrap();
    assert_eq!(
        super::test_stop_wake(
            &reopened,
            stop_command,
            project,
            wake,
            1,
            WakeStopReason::AttemptsExhausted,
        )
        .unwrap(),
        receipt
    );
    let history = reopened.wake_history(project, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, wake);
    assert_eq!(history[0].state, WakeState::Stopped);
    assert_eq!(history[0].attempts, 1);
    assert_eq!(history[0].revision, 2);
    assert_eq!(
        history[0].stop_reason,
        Some(WakeStopReason::AttemptsExhausted)
    );
    let stale_stop = super::test_stop_wake(
        &reopened,
        CommandId::new(),
        project,
        wake,
        1,
        WakeStopReason::AttemptsExhausted,
    );
    assert!(
        matches!(stale_stop, Err(StoreError::RevisionConflict)),
        "{stale_stop:?}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration scenario checks cursor, snapshot, and live-blocker revalidation before dormancy."
)]
fn checked_dormancy_rechecks_snapshot_cursor_and_live_blockers() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "checked-lifecycle-test");
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![source_revision()],
    );
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    let guard = LifecyclePreconditions {
        expected_snapshot_cursor: snapshot.cursor,
        expected_control_revision: 0,
        now: Timestamp::now(),
    };
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            guard,
        ),
        Err(StoreError::LifecycleBlocked)
    ));

    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, fence)
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            store.snapshot(project).unwrap().tasks[0].queue_items[0].id,
            seat,
            hull_core::QueueItemCloseReason::Cancelled,
            fence,
        )
        .unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::RevisionConflict)
    ));
    super::test_set_human_control_lease(
        &store,
        CommandId::new(),
        project,
        seat,
        0,
        Some(hull_store::HumanControlLease {
            project,
            seat,
            generation: fence.generation,
            control_revision: 1,
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        }),
    )
    .unwrap();
    let control_snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: control_snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: control_snapshot.cursor,
                expected_control_revision: 1,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::LifecycleBlocked)
    ));
    let revoke = CommandId::new();
    super::test_set_human_control_lease(&store, revoke, project, seat, 1, None).unwrap();
    let current = store.startup_snapshot(project, 100).unwrap();
    let receipt = super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        seat,
        1,
        SeatLifecycleState::Dormant,
        Timestamp::now(),
        source_revision(),
        fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: current.cursor,
            expected_control_revision: 2,
            now: Timestamp::now(),
        },
    )
    .unwrap();
    assert_eq!(receipt.last_cursor.unwrap().get(), current.cursor.get() + 1);
    assert_eq!(
        store.startup_snapshot(project, 100).unwrap().seats[0].state,
        SeatLifecycleState::Dormant
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Owner takeover, startup recovery, and settled-write idempotence."
)]
fn startup_reconciles_pending_staged_writes_using_recorded_owner() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let project;
    let command = CommandId::new();
    let path = ProjectRelativePath::new("notes/result.md").unwrap();
    let old_fence;
    {
        let store = Store::open(&database).unwrap();
        project = create_project(&store);
        let seat = SeatId::new();
        let (task, _) = create_task(&store, project, seat);
        old_fence = acquire(&store, project, seat, "staged-reconcile-old");
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    old_fence,
                    vec![source_revision()],
                ),
            )
            .unwrap();
        store
            .prepare_staged_write(
                command,
                &project_root,
                project,
                run,
                path.clone(),
                None,
                b"recovered bytes",
                old_fence,
            )
            .unwrap();
        let snapshot = store.startup_snapshot(project, 100).unwrap();
        assert_eq!(snapshot.staged_writes.len(), 1);
        assert_eq!(snapshot.staged_writes[0].command_id, command);
        assert_eq!(snapshot.staged_writes[0].owner_fence, old_fence);
        assert!(matches!(
            store.startup_snapshot(project, 3),
            Err(StoreError::LimitExceeded)
        ));
    }
    let reopened = Store::open(&database).unwrap();
    reopened
        .release_owner_during_recovery(project, old_fence, "staged-reconcile-old")
        .unwrap();
    let replacement_owner = reopened
        .acquire_owner_during_recovery(
            project,
            old_fence.seat,
            "staged-reconcile-new",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    assert_ne!(replacement_owner, old_fence);
    let records = reopened
        .reconcile_staged_writes_for_project(&project_root, project, 10)
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].command_id, command);
    assert_eq!(records[0].status, hull_core::FileWriteStatus::Installed);
    assert_eq!(
        std::fs::read(project_root.join("notes/result.md")).unwrap(),
        b"recovered bytes"
    );
    let target = project_root.join("notes/result.md");
    std::fs::remove_file(&target).unwrap();
    let stage = project_root
        .join(".hull/staging")
        .join(format!("{command}.stage"));
    std::fs::write(&stage, b"recovered bytes").unwrap();
    assert_eq!(
        reopened
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    assert_eq!(
        reopened
            .reconcile_staged_writes_for_project(&project_root, project, 10)
            .unwrap()
            .len(),
        0
    );
    assert!(
        !target.exists(),
        "startup reconciliation must not reinstall a settled file"
    );
    drop(reopened);
    let reopened_again = Store::open(&database).unwrap();
    std::fs::write(&stage, b"recovered bytes").unwrap();
    assert_eq!(
        reopened_again
            .reconcile_staged_writes_for_project(&project_root, project, 10)
            .unwrap()
            .len(),
        0,
        "startup reconciliation should ignore already settled intents"
    );
    assert!(
        !target.exists(),
        "reopened reconciliation must not reinstall a settled file"
    );
    let settlements = reopened_again
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::FileWriteSettled { command: id, .. } if id == command
            )
        })
        .count();
    assert_eq!(settlements, 1);
}

#[test]
fn project_human_control_lease_blocks_reconciliation_without_installing_or_settling() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let owner_fence = acquire(&store, project, seat, "reconcile-human-gate");
    let controlled_seat = SeatId::new();
    let control_fence = acquire(&store, project, controlled_seat, "project-human-control");
    super::test_set_human_control_lease(
        &store,
        CommandId::new(),
        project,
        controlled_seat,
        0,
        Some(hull_store::HumanControlLease {
            project,
            seat: controlled_seat,
            generation: control_fence.generation,
            control_revision: 1,
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        }),
    )
    .unwrap();
    let (_, command) = prepare_staged_write(
        &store,
        &root,
        project,
        task,
        owner_fence,
        "draft.txt",
        b"pending content",
    );

    assert!(matches!(
        store.reconcile_staged_writes_for_project(&root, project, 10),
        Err(StoreError::HumanControlActive)
    ));
    assert!(!root.join("draft.txt").exists());
    let pending = store.startup_snapshot(project, 100).unwrap().staged_writes;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].command_id, command);
}

#[test]
fn staged_write_reconciliation_limit_fails_before_any_write_is_installed() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, _) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "reconcile-limit");
    let (_, first) =
        prepare_staged_write(&store, &root, project, task, fence, "first.txt", b"first");
    let (_, second) =
        prepare_staged_write(&store, &root, project, task, fence, "second.txt", b"second");

    assert!(matches!(
        store.reconcile_staged_writes_for_project(&root, project, 1),
        Err(StoreError::LimitExceeded)
    ));
    assert!(!root.join("first.txt").exists());
    assert!(!root.join("second.txt").exists());
    let pending = store.startup_snapshot(project, 100).unwrap().staged_writes;
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().any(|write| write.command_id == first));
    assert!(pending.iter().any(|write| write.command_id == second));
}

#[test]
fn staged_write_reconciliation_does_not_create_intents() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);

    assert_eq!(
        store
            .reconcile_staged_writes_for_project(&root, project, 10)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    assert!(!root.join(".hull").exists());
}

#[test]
fn pending_staged_write_blocks_dormancy_until_reconciled() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let seat = SeatId::new();
    let (task, queue_item) = create_task(&store, project, seat);
    let fence = acquire(&store, project, seat, "lifecycle-staged-write");
    let (run, _) = prepare_staged_write(
        &store,
        &root,
        project,
        task,
        fence,
        "pending.txt",
        b"pending",
    );
    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, fence)
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            queue_item,
            seat,
            hull_core::QueueItemCloseReason::Cancelled,
            fence,
        )
        .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();

    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            seat,
            1,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::LifecycleBlocked)
    ));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One timing-controlled scenario proves only due retry wakes block dormancy."
)]
fn only_due_retry_wakes_block_dormancy() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let source_seat = SeatId::new();
    let target_seat = SeatId::new();
    let (task, source_item) = create_task(&store, project, source_seat);
    let source_fence = acquire(&store, project, source_seat, "wake-source");
    store
        .handoff(
            CommandId::new(),
            task,
            source_item,
            QueueItemId::new(),
            source_seat,
            target_seat,
            source_fence,
        )
        .unwrap();
    let target_item = store
        .snapshot(project)
        .unwrap()
        .tasks
        .into_iter()
        .flat_map(|task| task.queue_items)
        .find(|item| item.owner == target_seat && item.state == "pending")
        .unwrap()
        .id;
    let target_fence = acquire(&store, project, target_seat, "wake-target");
    let wake = store.pending_wakes(project).unwrap()[0].id;
    super::test_defer_wake(
        &store,
        CommandId::new(),
        project,
        wake,
        0,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
        WakeFailure::Transient,
    )
    .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            target_item,
            target_seat,
            hull_core::QueueItemCloseReason::Cancelled,
            target_fence,
        )
        .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        target_seat,
        1,
        SeatLifecycleState::Dormant,
        Timestamp::now(),
        source_revision(),
        target_fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision: 0,
            now: Timestamp::now(),
        },
    )
    .expect("a future retry must not block dormancy");

    let snapshot = store.startup_snapshot(project, 100).unwrap();
    super::test_set_seat_lifecycle_checked(
        &store,
        CommandId::new(),
        project,
        target_seat,
        2,
        SeatLifecycleState::Awake,
        Timestamp::now(),
        source_revision(),
        target_fence,
        LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision: 0,
            now: Timestamp::now(),
        },
    )
    .unwrap();
    super::test_defer_wake(
        &store,
        CommandId::new(),
        project,
        wake,
        1,
        Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::minutes(1)),
        WakeFailure::Transient,
    )
    .unwrap();
    let snapshot = store.startup_snapshot(project, 100).unwrap();
    assert!(matches!(
        super::test_set_seat_lifecycle_checked(
            &store,
            CommandId::new(),
            project,
            target_seat,
            3,
            SeatLifecycleState::Dormant,
            Timestamp::now(),
            source_revision(),
            target_fence,
            LifecyclePreconditions {
                expected_snapshot_cursor: snapshot.cursor,
                expected_control_revision: 0,
                now: Timestamp::now(),
            },
        ),
        Err(StoreError::LifecycleBlocked)
    ));
}
