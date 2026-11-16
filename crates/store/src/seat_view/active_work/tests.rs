use super::*;
use crate::{CommandId, NewRun, RunState};
use hull_core::RunTarget;
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
}

impl Fixture {
    fn new() -> Self {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Scratch", directory.path())
            .unwrap();
        let seat = SeatId::new();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        let task = TaskId::new();
        store
            .create_task(CommandId::new(), project, task, "Work", seat)
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        Self {
            directory,
            store,
            project,
            seat,
            task,
            run,
        }
    }
}

#[test]
fn seat_projection_reports_persisted_runs_without_claiming_live_execution() {
    let fixture = Fixture::new();
    let snapshot = fixture.store.active_work_seats(fixture.project).unwrap();
    assert_eq!(snapshot.project, fixture.project);
    assert_eq!(
        snapshot.seats,
        vec![ActiveWorkSeat {
            seat: fixture.seat,
            running: Some((fixture.run, fixture.task))
        }]
    );
    fixture
        .store
        .finish_run(fixture.run, RunState::Completed, fixture.seat, None)
        .unwrap();
    let snapshot = fixture.store.active_work_seats(fixture.project).unwrap();
    assert_eq!(
        snapshot.seats,
        vec![ActiveWorkSeat {
            seat: fixture.seat,
            running: None
        }]
    );
}

#[test]
fn seat_projection_keeps_existing_roster_order() {
    let fixture = Fixture::new();
    let second = SeatId::new();
    fixture
        .store
        .create_seat(CommandId::new(), fixture.project, second, "Other", "worker")
        .unwrap();
    let narrow = fixture.store.active_work_seats(fixture.project).unwrap();
    let complete = fixture
        .store
        .seat_view_snapshot(fixture.project, 500)
        .unwrap();
    assert_eq!(
        narrow
            .seats
            .iter()
            .map(|seat| seat.seat)
            .collect::<Vec<_>>(),
        complete
            .seats
            .iter()
            .map(|seat| seat.seat)
            .collect::<Vec<_>>()
    );
}

#[test]
fn seat_projection_accepts_empty_project_and_rejects_missing_project() {
    let fixture = Fixture::new();
    let project = ProjectId::new();
    let root = fixture.directory.path().join("empty");
    std::fs::create_dir(&root).unwrap();
    fixture
        .store
        .create_project(CommandId::new(), project, "Empty", &root)
        .unwrap();
    assert!(
        fixture
            .store
            .active_work_seats(project)
            .unwrap()
            .seats
            .is_empty()
    );
    assert!(matches!(
        fixture.store.active_work_seats(ProjectId::new()),
        Err(StoreError::ProjectNotFound)
    ));
}

#[test]
fn seat_projection_rejects_more_than_500_seats_without_partial_results() {
    let fixture = Fixture::new();
    let mut connection =
        rusqlite::Connection::open(fixture.directory.path().join("store.sqlite")).unwrap();
    let transaction = connection.transaction().unwrap();
    for _ in 0..499 {
        transaction.execute("INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,'extra','worker','2025-01-01T00:00:00Z')", params![SeatId::new().to_string(), fixture.project.to_string()]).unwrap();
    }
    transaction.commit().unwrap();
    assert_eq!(
        fixture
            .store
            .active_work_seats(fixture.project)
            .unwrap()
            .seats
            .len(),
        500
    );
    connection.execute("INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,'extra','worker','2025-01-01T00:00:00Z')", params![SeatId::new().to_string(), fixture.project.to_string()]).unwrap();
    assert!(matches!(
        fixture.store.active_work_seats(fixture.project),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn seat_projection_rejects_oversized_run_id_and_foreign_task() {
    let fixture = Fixture::new();
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("store.sqlite")).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
        .execute(
            "UPDATE runs SET id=?1 WHERE id=?2",
            params!["x".repeat(10_000), fixture.run.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture.store.active_work_seats(fixture.project),
        Err(StoreError::MalformedRecord)
    ));
    let other_project = ProjectId::new();
    let root = fixture.directory.path().join("other");
    std::fs::create_dir(&root).unwrap();
    fixture
        .store
        .create_project(CommandId::new(), other_project, "Other", &root)
        .unwrap();
    let other_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            other_project,
            other_seat,
            "Other",
            "worker",
        )
        .unwrap();
    let other_task = TaskId::new();
    fixture
        .store
        .create_task(
            CommandId::new(),
            other_project,
            other_task,
            "Other",
            other_seat,
        )
        .unwrap();
    connection
        .execute(
            "UPDATE runs SET id=?1, task_id=?2 WHERE seat_id=?3",
            params![
                fixture.run.to_string(),
                other_task.to_string(),
                fixture.seat.to_string()
            ],
        )
        .unwrap();
    assert!(matches!(
        fixture.store.active_work_seats(fixture.project),
        Err(StoreError::MalformedRecord)
    ));
}

#[test]
fn seat_projection_uses_one_snapshot_during_a_concurrent_run_completion() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::{sync::mpsc, time::Duration};
    let fixture = Fixture::new();
    let path = fixture.directory.path().join("store.sqlite");
    let run = fixture.run.to_string();
    let (ready, wait) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let connection = rusqlite::Connection::open(path).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        connection
            .execute("UPDATE runs SET state='completed' WHERE id=?1", [run])
            .unwrap();
        done.send(()).unwrap();
    });
    let mut triggered = false;
    fixture
        .store
        .with_connection(|connection| {
            connection.authorizer(Some(move |context: AuthContext<'_>| {
                if !triggered
                    && matches!(
                        context.action,
                        AuthAction::Read {
                            table_name: "runs",
                            column_name: "seat_id"
                        }
                    )
                {
                    triggered = true;
                    ready.send(()).unwrap();
                    completed.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Authorization::Allow
            }))?;
            Ok(())
        })
        .unwrap();
    let snapshot = fixture.store.active_work_seats(fixture.project).unwrap();
    writer.join().unwrap();
    fixture
        .store
        .with_connection(|connection| {
            connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(snapshot.seats[0].running, Some((fixture.run, fixture.task)));
    assert_eq!(
        fixture
            .store
            .active_work_seats(fixture.project)
            .unwrap()
            .seats[0]
            .running,
        None
    );
}

#[test]
fn seat_projection_rejects_oversized_seat_id() {
    let fixture = Fixture::new();
    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("store.sqlite")).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
        .execute(
            "UPDATE seats SET id=?1 WHERE id=?2",
            params!["x".repeat(10_000), fixture.seat.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture.store.active_work_seats(fixture.project),
        Err(StoreError::MalformedRecord)
    ));
}
