#![cfg(test)]

mod pending_admission;
mod task_scope;
mod user_profile_api;

mod away;
mod briefing_authorization;
mod completed_results;
mod coordinator;
mod decisions;
mod project_lead;
mod project_roster;
mod project_tree;
mod restart_recovery;
mod seat_todo;
mod seat_view_acceptance;
mod transaction_replay;
mod transactions;
mod workflows;

use hull_core::{ProjectId, Scope, SeatId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn pending_wakes(
    store: &Store,
    project: ProjectId,
) -> Result<Vec<hull_core::WakeIntent>, StoreError> {
    store.pending_wakes_due(
        project,
        hull_core::Timestamp::from_utc(jiff::Timestamp::MAX).unwrap(),
        10_000,
    )
}

fn work_input() -> Vec<hull_core::Message> {
    vec![hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Do the requested work.".into(),
        }],
    )]
}

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

fn ensure_test_seat(store: &Store, project: ProjectId, seat: SeatId) -> Result<(), StoreError> {
    let snapshot = store.seat_view_snapshot(project, 500)?;
    if !snapshot.seats.iter().any(|view| view.seat == seat) {
        store.create_seat(project, seat, "Test worker", "worker")?;
    }
    Ok(())
}

fn project_free_lead_fixture() -> (TempDir, Store, rusqlite::Connection, ProjectId, SeatId) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    store
        .create_project(project, "Project", std::path::Path::new("/project"))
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
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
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
fn previous_schema_is_moved_aside_and_reported_without_losing_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    store
        .create_project(project, "Preserved", std::path::Path::new("/project"))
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
fn pending_messages_keep_chronological_order_across_fractional_precision_and_reopen() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Message order", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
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
            user_message: None,
        };
        store.insert_pending_message(&message, None).unwrap();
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

/// Starts `run` for `seat` on `target` with the fixture route and model.
fn begin_run(store: &Store, run: hull_core::RunId, target: hull_core::RunTarget, seat: SeatId) {
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target,
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
}
