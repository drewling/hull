#![cfg(test)]

mod pending_admission;
mod pending_pin;
mod user_profile_api;

use hull_core::{CommandId, ProjectId, Scope, SeatId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

fn ensure_test_seat(store: &Store, project: ProjectId, seat: SeatId) -> Result<(), StoreError> {
    let snapshot = store.seat_view_snapshot(project, 500)?;
    if !snapshot.seats.iter().any(|view| view.seat == seat) {
        store.create_seat(CommandId::new(), project, seat, "Test worker", "worker")?;
    }
    Ok(())
}

fn project_free_lead_fixture() -> (TempDir, Store, rusqlite::Connection, ProjectId, SeatId) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let database = rusqlite::Connection::open(&path).unwrap();
    let lead = SeatId::new();
    database
        .execute(
            "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
            [lead.to_string()],
        )
        .unwrap();
    let saved: String = database
        .query_row(
            "SELECT id FROM seats WHERE project_id IS NULL AND role='lead'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, lead.to_string());
    (directory, store, database, project, lead)
}

#[test]
fn project_free_lead_identity_controls_run_ownership() {
    let (_directory, store, _database, _project, lead) = project_free_lead_fixture();
    let run = hull_store::NewRun {
        id: hull_core::RunId::new(),
        target: hull_core::RunTarget::Host,
        seat: lead,
        route_id: "route".into(),
        model: "model".into(),
    };
    store.begin_run(&run).unwrap();
    store
        .finish_run(run.id, hull_core::RunState::Completed, lead, None)
        .unwrap();
    let wrong = hull_store::NewRun {
        id: hull_core::RunId::new(),
        seat: SeatId::new(),
        ..run
    };
    assert!(matches!(
        store.begin_run(&wrong),
        Err(StoreError::WrongOwner)
    ));
}

#[test]
fn project_free_lead_is_unique_without_a_reserved_id() {
    let (_directory, store, database, project, _lead) = project_free_lead_fixture();
    let insert = "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,'Seat',?3,'2026-01-01T00:00:00Z')";
    assert!(
        database
            .execute(
                insert,
                rusqlite::params![SeatId::new().to_string(), Option::<String>::None, "lead"]
            )
            .is_err()
    );
    let worker = SeatId::new();
    database
        .execute(
            insert,
            rusqlite::params![worker.to_string(), Option::<String>::None, "worker"],
        )
        .unwrap();
    let worker_run = hull_store::NewRun {
        id: hull_core::RunId::new(),
        target: hull_core::RunTarget::Host,
        seat: worker,
        route_id: "route".into(),
        model: "model".into(),
    };
    store.begin_run(&worker_run).unwrap();
    store
        .finish_run(worker_run.id, hull_core::RunState::Completed, worker, None)
        .unwrap();
    database
        .execute(
            insert,
            rusqlite::params![SeatId::new().to_string(), project.to_string(), "lead"],
        )
        .unwrap();
}

#[test]
fn project_survives_reopening() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Persisted",
            std::path::Path::new("/project"),
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let page = reopened.list_projects(0, 10).unwrap();
    assert!(
        page.projects
            .iter()
            .any(|item| item.id == project && item.name == "Persisted")
    );
}

#[test]
fn opening_an_unrecognized_database_keeps_its_contents() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES('keep me');",
        )
        .unwrap();
    drop(connection);
    match Store::open(&path) {
        Ok(store) => {
            let backup_name = store
                .moved_aside_as()
                .expect("moving unknown data must be reported");
            let backup = rusqlite::Connection::open(directory.path().join(backup_name)).unwrap();
            let value: String = backup
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep me");
        }
        Err(_) => {
            let original = rusqlite::Connection::open(&path).unwrap();
            let value: String = original
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep me");
        }
    }
}

#[test]
fn portable_definition_schema_reset_preserves_old_mirror() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE portable_project_definitions(project_id TEXT, source_hash TEXT);
         INSERT INTO portable_project_definitions VALUES('original-project', 'original-hash');
         PRAGMA user_version=80;",
        )
        .unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v80.bak"));
    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v80.bak")).unwrap();
    let (project, hash): (String, String) = backup
        .query_row(
            "SELECT project_id,source_hash FROM portable_project_definitions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (project.as_str(), hash.as_str()),
        ("original-project", "original-hash")
    );
}

#[test]
fn schema_79_database_is_preserved_and_reported_on_open() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Preserved seat schema",
            std::path::Path::new("/project"),
        )
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 79).unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v79.bak"));
    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v79.bak")).unwrap();
    let name: String = backup
        .query_row(
            "SELECT name FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(name, "Preserved seat schema");
}

#[test]
fn schema_91_is_moved_aside_and_reported_without_losing_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Preserved",
            std::path::Path::new("/project"),
        )
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 91).unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v91.bak"));
    assert!(reopened.list_projects(0, 10).unwrap().projects.is_empty());
    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v91.bak")).unwrap();
    let preserved: String = backup
        .query_row(
            "SELECT name FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "Preserved");
}

#[test]
fn previous_schema_is_moved_aside_and_reported_without_losing_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(
            CommandId::new(),
            project,
            "Preserved",
            std::path::Path::new("/project"),
        )
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE events(payload TEXT NOT NULL)")
        .unwrap();
    connection
        .execute(
            "INSERT INTO events(payload) VALUES(json_object('scope', json_object('project', ?1)))",
            [project.to_string()],
        )
        .unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some("hull.sqlite3.v77.bak"));
    assert!(reopened.list_projects(0, 10).unwrap().projects.is_empty());
    let backup = rusqlite::Connection::open(directory.path().join("hull.sqlite3.v77.bak")).unwrap();
    let preserved: String = backup
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "Preserved");
    let old_scope_project: String = backup
        .query_row(
            "SELECT json_extract(payload, '$.scope.project') FROM events",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_scope_project, project.to_string());
}

#[test]
fn previous_backup_is_never_overwritten_by_another_reset() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let backup = directory.path().join("hull.sqlite3.v77.bak");
    let store = Store::open(&path).unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);
    std::fs::write(&backup, b"existing backup").unwrap();

    assert!(Store::open(&path).is_err());
    assert_eq!(std::fs::read(&backup).unwrap(), b"existing backup");
    let connection = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 77);
}

#[test]
fn project_list_reflects_cross_project_updates() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let first = ProjectId::new();
    let second = ProjectId::new();
    let first_root = directory.path().join(format!("project-{first}"));
    let second_root = directory.path().join(format!("project-{second}"));
    std::fs::create_dir_all(&first_root).unwrap();
    std::fs::create_dir_all(&second_root).unwrap();
    store
        .create_project(CommandId::new(), first, "First", &first_root)
        .unwrap();
    store
        .create_project(CommandId::new(), second, "Second", &second_root)
        .unwrap();
    let baseline = store.list_projects(0, 10).unwrap();
    assert_eq!(baseline.projects.len(), 2);

    let third = ProjectId::new();
    let third_root = directory.path().join(format!("project-{third}"));
    std::fs::create_dir_all(&third_root).unwrap();
    store
        .create_project(CommandId::new(), third, "Third", &third_root)
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            first,
            SeatId::new(),
            "Builder",
            "implementer",
        )
        .unwrap();
    store.rename_project(second, "Renamed").unwrap();
    store.set_project_archived(first, true).unwrap();
    store
        .reorder_project(CommandId::new(), second, None)
        .unwrap();

    let fourth = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            fourth,
            "Beyond captured horizon",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let current = store.list_projects(0, 10).unwrap();
    let project_named = |id| {
        current
            .projects
            .iter()
            .find(|project| project.id == id)
            .unwrap()
    };
    assert_eq!(project_named(third).name, "Third");
    assert_eq!(project_named(second).name, "Renamed");
    assert_eq!(project_named(second).archived_at, None);
    assert!(project_named(first).archived_at.is_some());
}

mod away;
mod briefing_authorization;
mod coordinator;
mod decisions;
mod project_active_work;
mod project_mutation;
mod project_roster;
mod project_tree;
mod restart_recovery;
mod seat_start;
mod seat_todo;
mod seat_view_acceptance;
mod transaction_replay;
mod transactions;
mod workflows;

mod completed_results;

#[test]
fn pending_messages_keep_chronological_order_across_fractional_precision_and_reopen() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Message order",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    for (text, timestamp) in [
        ("later", "2026-11-11T00:00:00.1Z"),
        ("earlier", "2026-11-11T00:00:00Z"),
        ("between", "2026-11-11T00:00:00.000000001Z"),
    ] {
        let message = hull_store::PendingMessage {
            id: hull_core::MessageId::new(),
            seat,
            work: None,
            from_seat: seat,
            text: text.into(),
            display_text: None,
            created_at: hull_core::Timestamp::from_utc(timestamp.parse().unwrap()).unwrap(),
        };
        store.insert_pending_message(&message, None, None).unwrap();
    }
    drop(store);
    let reopened = Store::open(&path).unwrap();
    let messages = reopened.pending_messages(Some(project)).unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["earlier", "between", "later"]
    );
}
