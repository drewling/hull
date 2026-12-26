use super::*;
use crate::test_support::{add_seat, begin_run, commit_during_read};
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
            .create_project(project, "Scratch", directory.path())
            .unwrap();
        let seat = add_seat(&store, project, "Worker");
        let task = TaskId::new();
        store.create_task(project, task, "Work", seat).unwrap();
        let run = begin_run(&store, RunTarget::Project { project, task }, seat);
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
fn seat_projection_keeps_existing_roster_order() {
    let fixture = Fixture::new();
    add_seat(&fixture.store, fixture.project, "Other");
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
        .create_project(project, "Empty", &root)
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
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
}

#[test]
fn seat_projection_rejects_malformed_ids_and_foreign_task() {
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
        Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord
        ))
    ));
    let other_project = ProjectId::new();
    let root = fixture.directory.path().join("other");
    std::fs::create_dir(&root).unwrap();
    fixture
        .store
        .create_project(other_project, "Other", &root)
        .unwrap();
    let other_seat = add_seat(&fixture.store, other_project, "Other");
    let other_task = TaskId::new();
    fixture
        .store
        .create_task(other_project, other_task, "Other", other_seat)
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
        Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord
        ))
    ));
    connection
        .execute(
            "UPDATE runs SET id=?1, task_id=?2 WHERE seat_id=?3",
            params![
                fixture.run.to_string(),
                fixture.task.to_string(),
                fixture.seat.to_string()
            ],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE seats SET id=?1 WHERE id=?2",
            params!["x".repeat(10_000), fixture.seat.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture.store.active_work_seats(fixture.project),
        Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord
        ))
    ));
}

#[test]
fn seat_projection_uses_one_snapshot_during_a_concurrent_run_completion() {
    let fixture = Fixture::new();
    let run = fixture.run.to_string();
    let finish_write = commit_during_read(
        &fixture.store,
        fixture.directory.path().join("store.sqlite"),
        ("runs", "seat_id"),
        move |transaction| {
            transaction
                .execute("UPDATE runs SET state='completed' WHERE id=?1", [run])
                .unwrap();
        },
    );
    let snapshot = fixture.store.active_work_seats(fixture.project).unwrap();
    finish_write();
    assert_eq!(snapshot.seats[0].running, Some((fixture.run, fixture.task)));
    let later = fixture.store.active_work_seats(fixture.project).unwrap();
    assert_eq!(later.seats[0].running, None);
}
