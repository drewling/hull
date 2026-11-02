use hull_core::{CommandId, EventCursor, ProjectId, SeatId};
use hull_store::{Store, StoreError};
use rusqlite::Connection;
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

#[test]
fn project_and_seat_roster_persists_events_and_replays_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let create_project = CommandId::new();
    let create_seat = CommandId::new();
    let seat = SeatId::new();

    let store = Store::open(&database).unwrap();
    let project_receipt = store
        .create_project(create_project, project, "Hull")
        .unwrap();
    let seat_receipt = store
        .create_seat(create_seat, project, seat, "Builder", "implementer")
        .unwrap();
    let initial = store.project_roster(project, 10).unwrap();
    assert_eq!(initial.project.id, project);
    assert_eq!(initial.project.name, "Hull");
    assert!(initial.project.created_at.is_some());
    assert_eq!(initial.seats.len(), 1);
    assert_eq!(initial.seats[0].id, seat);
    assert_eq!(initial.seats[0].project, project);
    assert_eq!(initial.seats[0].name, "Builder");
    assert_eq!(initial.seats[0].role, "implementer");
    assert!(initial.seats[0].created_at <= hull_core::Timestamp::now());
    let startup = store.startup_snapshot(project, 10).unwrap();
    assert_eq!(startup.seats.len(), 1);
    assert_eq!(startup.seats[0].seat, seat);
    assert_eq!(startup.seats[0].state, hull_core::SeatLifecycleState::Awake);
    assert_eq!(
        startup.seats[0].last_activity_utc,
        initial.seats[0].created_at
    );
    assert_eq!(startup.seats[0].revision, 1);
    assert_eq!(initial.cursor, seat_receipt.last_cursor.unwrap());
    assert_eq!(project_receipt.command_id, create_project);
    assert_eq!(seat_receipt.command_id, create_seat);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .create_project(create_project, project, "Hull")
            .unwrap(),
        project_receipt
    );
    assert!(matches!(
        reopened.create_project(create_project, project, "Renamed"),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        reopened
            .create_seat(create_seat, project, seat, "Builder", "implementer")
            .unwrap(),
        seat_receipt
    );
    let roster = reopened.project_roster(project, 10).unwrap();
    assert_eq!(roster, initial);
    let events = reopened
        .events_after(project, EventCursor::ZERO, 20)
        .unwrap()
        .events;
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::ProjectCreated { .. }
                    | hull_core::DomainEvent::SeatCreated { .. }
            ))
            .count(),
        2
    );
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::SeatCreated { seat: event_seat, role, .. }
            if *event_seat == seat && role == "implementer"
    )));
}

#[test]
fn roster_rejects_conflicting_replay_invalid_role_and_missing_project_without_events() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Hull")
        .unwrap();

    let command = CommandId::new();
    let seat = SeatId::new();
    let first = store
        .create_seat(command, project, seat, "Builder", "implementer")
        .unwrap();
    assert!(matches!(
        store.create_seat(command, project, seat, "Builder", "reviewer"),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(
        store
            .create_seat(CommandId::new(), project, SeatId::new(), "Invalid", "  ")
            .is_err()
    );
    assert!(matches!(
        store.create_seat(
            CommandId::new(),
            project,
            SeatId::new(),
            "Invalid",
            &"r".repeat(129)
        ),
        Err(StoreError::InvalidSeatRole)
    ));
    assert!(matches!(
        store.create_seat(
            CommandId::new(),
            project,
            SeatId::new(),
            "Invalid",
            "bad\nrole"
        ),
        Err(StoreError::InvalidSeatRole)
    ));
    assert!(matches!(
        store.create_seat(
            CommandId::new(),
            ProjectId::new(),
            SeatId::new(),
            "Orphan",
            "implementer"
        ),
        Err(StoreError::ProjectNotFound)
    ));
    let other_project = ProjectId::new();
    store
        .create_project(CommandId::new(), other_project, "Other")
        .unwrap();
    assert!(matches!(
        store.create_seat(
            CommandId::new(),
            other_project,
            seat,
            "Wrong project",
            "implementer"
        ),
        Err(StoreError::SeatAlreadyExists)
    ));
    assert_eq!(
        store
            .events_after(other_project, EventCursor::ZERO, 20)
            .unwrap()
            .events
            .len(),
        1
    );
    let roster = store.project_roster(project, 10).unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(roster.seats[0].id, seat);
    assert_eq!(
        store
            .events_after(project, EventCursor::ZERO, 20)
            .unwrap()
            .events
            .len(),
        2
    );
    assert_eq!(
        store
            .create_seat(command, project, seat, "Builder", "implementer")
            .unwrap(),
        first
    );
}

#[test]
fn roster_read_is_bounded_and_has_deterministic_order() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Hull")
        .unwrap();
    for index in 0..3 {
        store
            .create_seat(
                CommandId::new(),
                project,
                SeatId::new(),
                &format!("Seat {index}"),
                "worker",
            )
            .unwrap();
    }
    let page = store.project_roster(project, 2).unwrap();
    assert_eq!(page.seats.len(), 2);
    assert!(page.has_more);
    assert!(
        page.seats
            .windows(2)
            .all(|pair| { (pair[0].created_at, pair[0].id) <= (pair[1].created_at, pair[1].id) })
    );
    assert!(store.project_roster(project, 0).is_err());
    assert!(store.project_roster(project, 501).is_err());
    assert!(matches!(
        store.project_roster(ProjectId::new(), 1),
        Err(StoreError::ProjectNotFound)
    ));
}

#[test]
fn version_nine_projects_migrate_with_unknown_creation_time() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    {
        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE tasks(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), title TEXT NOT NULL);
                 CREATE TABLE queue_items(
                     id TEXT PRIMARY KEY,
                     task_id TEXT NOT NULL REFERENCES tasks(id),
                     owner TEXT NOT NULL,
                     state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled','handed_off')),
                     predecessor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED,
                     successor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED,
                     version INTEGER NOT NULL DEFAULT 1
                 );
                 CREATE TABLE attempts(
                     run_id TEXT NOT NULL,
                     attempt_id TEXT NOT NULL,
                     PRIMARY KEY(run_id,attempt_id)
                 );
                 CREATE TABLE events(cursor INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE, project_id TEXT NOT NULL REFERENCES projects(id), payload TEXT NOT NULL);
                 CREATE TABLE wake_intents(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), task_id TEXT NOT NULL REFERENCES tasks(id), target_seat TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','delivered')), attempts INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO projects(id,name) VALUES ('PLACEHOLDER','Legacy');
                 PRAGMA user_version=9;",
            )
            .unwrap();
        connection
            .execute(
                "UPDATE projects SET id=?1 WHERE id='PLACEHOLDER'",
                [project.to_string()],
            )
            .unwrap();
    }

    let store = Store::open(&database).unwrap();
    let roster = store.project_roster(project, 10).unwrap();
    assert_eq!(roster.project.id, project);
    assert_eq!(roster.project.name, "Legacy");
    assert_eq!(roster.project.created_at, None);
    assert_eq!(roster.seats, Vec::new());
}

#[test]
fn version_thirty_one_backfills_missing_seat_lifecycle_from_creation_time() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let created_at;
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "Legacy project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Legacy seat", "worker")
            .unwrap();
        created_at = store.project_roster(project, 10).unwrap().seats[0].created_at;
    }
    {
        let connection = Connection::open(&database).unwrap();
        connection
            .execute(
                "DELETE FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
                rusqlite::params![project.to_string(), seat.to_string()],
            )
            .unwrap();
        connection
            .execute(
                "ALTER TABLE queue_items DROP COLUMN handoff_context_json",
                [],
            )
            .unwrap();
        connection
            .execute_batch(
                "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
                 DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
                 DROP TABLE IF EXISTS blocked_run_resumes;
                 ALTER TABLE seats DROP COLUMN working_directory_path;
                 ALTER TABLE seats DROP COLUMN working_directory_revision;
                 ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
                 DROP TABLE work_outcomes; ALTER TABLE work_acceptances DROP COLUMN outcome_revision; DROP INDEX manual_compact_caller_requests_by_seat; DROP TABLE manual_compact_caller_requests; DROP TABLE host_conversation_draft; DROP TABLE host_conversation_turns; DROP TABLE routine_send_command_reservations; DROP TABLE routine_send_operations; DROP TABLE user_behavior_cursors;",
            )
            .unwrap();
        connection
            .execute_batch(
                "ALTER TABLE wake_intents DROP COLUMN continuation_context;
                 PRAGMA user_version=31;",
            )
            .unwrap();
    }

    let migrated = Store::open(&database).unwrap();
    let snapshot = migrated.startup_snapshot(project, 10).unwrap();
    assert_eq!(snapshot.seats.len(), 1);
    assert_eq!(snapshot.seats[0].seat, seat);
    assert_eq!(
        snapshot.seats[0].state,
        hull_core::SeatLifecycleState::Awake
    );
    assert_eq!(snapshot.seats[0].last_activity_utc, created_at);
    assert_eq!(snapshot.seats[0].revision, 1);
}

#[test]
fn old_seat_created_event_without_role_remains_decodable() {
    let seat = SeatId::new();
    let event: hull_core::DomainEvent = serde_json::from_value(serde_json::json!({
        "kind": "seat_created",
        "data": {
            "seat": seat,
            "name": "Legacy seat"
        }
    }))
    .unwrap();
    assert!(matches!(
        event,
        hull_core::DomainEvent::SeatCreated { seat: event_seat, name, role }
            if event_seat == seat && name == "Legacy seat" && role.is_empty()
    ));
}

#[test]
fn project_list_persists_roots_mutations_and_active_first_order() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let root_a = directory.path().join("workspace-a");
    let root_b = directory.path().join("workspace-b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();
    let first = ProjectId::new();
    let second = ProjectId::new();
    let third = ProjectId::new();
    let store = Store::open(&database).unwrap();
    store
        .create_project_with_root(CommandId::new(), first, "First", &root_a)
        .unwrap();
    store
        .create_project_with_root(CommandId::new(), second, "Second", &root_b)
        .unwrap();
    store
        .create_project(CommandId::new(), third, "Legacy")
        .unwrap();

    let create = CommandId::new();
    let receipt = store.rename_project(create, first, "  Renamed  ").unwrap();
    assert_eq!(
        store.rename_project(create, first, "Renamed").unwrap(),
        receipt
    );
    assert!(matches!(
        store.rename_project(create, first, "Other"),
        Err(StoreError::CommandPayloadConflict)
    ));
    store
        .reorder_project(CommandId::new(), third, Some(first))
        .unwrap();
    store
        .set_project_archived(CommandId::new(), second, true)
        .unwrap();

    let page = store.list_projects(0, 2).unwrap();
    assert_eq!(page.projects.len(), 2);
    assert_eq!(page.projects[0].id, third);
    assert_eq!(page.projects[1].id, first);
    assert_eq!(page.projects[1].name, "Renamed");
    assert_eq!(page.projects[1].root.as_deref(), Some(root_a.as_path()));
    assert_eq!(page.next_offset, Some(2));
    let tail = store.list_projects(2, 2).unwrap();
    assert_eq!(tail.projects.len(), 1);
    assert_eq!(tail.projects[0].id, second);
    assert!(tail.projects[0].archived_at.is_some());
    assert_eq!(tail.next_offset, None);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let persisted = reopened.list_projects(0, 10).unwrap();
    assert_eq!(
        persisted.projects[1].root.as_deref(),
        Some(root_a.as_path())
    );
    assert_eq!(persisted.projects[0].id, third);
    assert_eq!(persisted.projects[0].root, None);
}

#[test]
fn reorder_project_propagates_late_sort_read_failure_without_mutation_or_event_or_receipt() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let first = ProjectId::new();
    let second = ProjectId::new();
    let malformed = ProjectId::new();
    let store = Store::open(&database).unwrap();
    for (project, name) in [
        (&first, "First"),
        (&second, "Second"),
        (&malformed, "Malformed"),
    ] {
        store
            .create_project(CommandId::new(), *project, name)
            .unwrap();
    }

    let connection = Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE projects SET sort_order=0 WHERE id=?1",
            [first.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE projects SET sort_order=1 WHERE id=?1",
            [second.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE projects SET sort_order='broken' WHERE id=?1",
            [malformed.to_string()],
        )
        .unwrap();
    drop(connection);

    let error = store
        .reorder_project(CommandId::new(), second, Some(first))
        .unwrap_err();
    assert!(matches!(
        error,
        StoreError::Sqlite(rusqlite::Error::InvalidColumnType(..))
    ));

    let connection = Connection::open(&database).unwrap();
    let project_orders = [&first, &second, &malformed]
        .iter()
        .map(|project| {
            connection
                .query_row(
                    "SELECT sort_order, typeof(sort_order) FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| {
                        Ok((
                            row.get::<_, rusqlite::types::Value>(0)?,
                            row.get::<_, String>(1)?,
                        ))
                    },
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    let event_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let receipt_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM receipts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        project_orders,
        vec![
            (rusqlite::types::Value::Integer(0), "integer".to_owned()),
            (rusqlite::types::Value::Integer(1), "integer".to_owned()),
            (
                rusqlite::types::Value::Text("broken".to_owned()),
                "text".to_owned()
            ),
        ]
    );
    assert_eq!(event_count, 3);
    assert_eq!(receipt_count, 3);
}
