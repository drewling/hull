use super::*;
use crate::{CommandId, NewRun};
use hull_core::{RunState, RunTarget};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::{sync::mpsc, time::Duration};

struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    target: ProjectId,
    owner: SeatId,
    run: RunId,
    task: TaskId,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let (source, target) = (ProjectId::new(), ProjectId::new());
        for (project, folder) in [(source, "source"), (target, "target")] {
            let path = root.path().join(folder);
            std::fs::create_dir(&path).unwrap();
            store
                .create_project(CommandId::new(), project, folder, &path)
                .unwrap();
        }
        let owner = SeatId::new();
        let source_task = TaskId::new();
        store
            .create_seat(CommandId::new(), source, owner, "Worker", "worker")
            .unwrap();
        store
            .create_task(CommandId::new(), source, source_task, "Source work", owner)
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project {
                    project: source,
                    task: source_task,
                },
                seat: owner,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let target_owner = SeatId::new();
        let task = TaskId::new();
        store
            .create_seat(CommandId::new(), target, target_owner, "Target", "worker")
            .unwrap();
        store
            .create_task(CommandId::new(), target, task, "Target work", target_owner)
            .unwrap();
        Self {
            root,
            store,
            target,
            owner,
            run,
            task,
        }
    }

    fn caller(&self) -> (RunId, AttemptId, SeatId) {
        (self.run, AttemptId::FIRST, self.owner)
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "One sequence verifies saved order, scope, staleness, and pagination together."
)]
fn reorder_work_preserves_tasks_rejects_stale_moves_and_pages_in_saved_order() {
    let fixture = Fixture::new();
    let target_owner = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            fixture.target,
            target_owner,
            "Other",
            "worker",
        )
        .unwrap();
    let second = TaskId::new();
    let third = TaskId::new();
    for (task, title) in [(second, "second"), (third, "third")] {
        fixture
            .store
            .create_task(CommandId::new(), fixture.target, task, title, target_owner)
            .unwrap();
    }
    let list = || {
        fixture
            .store
            .active_project_work_page(fixture.target, None, 10, fixture.caller())
            .unwrap()
    };
    let before = list();
    assert_eq!(
        before
            .items
            .iter()
            .map(|item| item.task)
            .collect::<Vec<_>>(),
        [fixture.task, second, third]
    );
    fixture
        .store
        .reorder_work(ReorderWorkInput {
            project: fixture.target,
            task: third,
            before: Some(fixture.task),
            expected_revision: 1,
            caller: fixture.caller(),
        })
        .unwrap();
    let moved = list();
    assert_eq!(
        moved.items.iter().map(|item| item.task).collect::<Vec<_>>(),
        [third, fixture.task, second]
    );
    assert!(matches!(
        fixture.store.reorder_work(ReorderWorkInput {
            project: fixture.target,
            task: fixture.task,
            before: None,
            expected_revision: 1,
            caller: fixture.caller(),
        }),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        fixture.store.reorder_work(ReorderWorkInput {
            project: fixture.target,
            task: third,
            before: Some(TaskId::new()),
            expected_revision: moved.items[0].work_order_revision,
            caller: fixture.caller(),
        }),
        Err(StoreError::TaskNotFound)
    ));
    assert!(matches!(
        fixture.store.reorder_work(ReorderWorkInput {
            project: fixture.target,
            task: third,
            before: None,
            expected_revision: moved.items[0].work_order_revision,
            caller: (fixture.run, AttemptId::FIRST.next().unwrap(), fixture.owner),
        }),
        Err(StoreError::WrongOwner)
    ));
    assert_eq!(list(), moved);
    let first = fixture
        .store
        .project_work_page(fixture.target, None, 1)
        .unwrap();
    assert_eq!(first.items[0].task, third);
    let second_page = fixture
        .store
        .project_work_page(fixture.target, first.next_after, 1)
        .unwrap();
    assert_eq!(second_page.items[0].task, fixture.task);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Both live seat runs must race one shared order revision."
)]
fn concurrent_seats_cannot_silently_overwrite_the_same_reorder() {
    let fixture = Fixture::new();
    let worker = SeatId::new();
    let second = TaskId::new();
    let third = TaskId::new();
    fixture
        .store
        .create_seat(CommandId::new(), fixture.target, worker, "Other", "worker")
        .unwrap();
    for task in [second, third] {
        fixture
            .store
            .create_task(CommandId::new(), fixture.target, task, "work", worker)
            .unwrap();
    }
    let other_run = RunId::new();
    fixture
        .store
        .begin_run(&NewRun {
            id: other_run,
            target: RunTarget::Project {
                project: fixture.target,
                task: second,
            },
            seat: worker,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles = [
        (fixture.caller(), None),
        ((other_run, AttemptId::FIRST, worker), Some(third)),
    ]
    .map(|(caller, before)| {
        let store = fixture.store.clone();
        let barrier = barrier.clone();
        let project = fixture.target;
        let task = fixture.task;
        std::thread::spawn(move || {
            barrier.wait();
            store.reorder_work(ReorderWorkInput {
                project,
                task,
                before,
                expected_revision: 1,
                caller,
            })
        })
    });
    let [left, right] = handles.map(|handle| handle.join().unwrap());
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    assert!(
        matches!(left, Err(StoreError::RevisionConflict))
            || matches!(right, Err(StoreError::RevisionConflict))
    );
    let page = fixture
        .store
        .project_work_page(fixture.target, None, 10)
        .unwrap();
    assert_eq!(page.total_count, 3);
    assert_eq!(
        page.items
            .iter()
            .filter(|item| item.task == fixture.task)
            .count(),
        1
    );
}

#[test]
fn targeted_project_requires_current_source_owner_and_active_project() {
    let fixture = Fixture::new();
    let validate = |project, caller| {
        fixture
            .store
            .validate_project_target_for_run_owner(project, caller)
    };
    validate(fixture.target, fixture.caller()).unwrap();
    assert!(matches!(
        validate(
            fixture.target,
            (fixture.run, AttemptId::FIRST, SeatId::new())
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        validate(
            fixture.target,
            (fixture.run, AttemptId::FIRST.next().unwrap(), fixture.owner)
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        validate(
            fixture.target,
            (RunId::new(), AttemptId::FIRST, fixture.owner)
        ),
        Err(StoreError::RunNotFound)
    ));
    assert!(matches!(
        validate(ProjectId::new(), fixture.caller()),
        Err(StoreError::ProjectNotFound)
    ));
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE projects SET archived_at='2026-01-01T00:00:00Z' WHERE id=?1",
            [fixture.target.to_string()],
        )
        .unwrap();
    assert!(matches!(
        validate(fixture.target, fixture.caller()),
        Err(StoreError::ProjectNotFound)
    ));
    connection
        .execute(
            "UPDATE projects SET archived_at=NULL WHERE id=?1",
            [fixture.target.to_string()],
        )
        .unwrap();
    fixture
        .store
        .finish_run(fixture.run, RunState::Completed, fixture.owner, None)
        .unwrap();
    assert!(matches!(
        validate(fixture.target, fixture.caller()),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn project_free_live_seat_can_select_an_active_project() {
    let fixture = Fixture::new();
    let seat = SeatId::new();
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection.execute("INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Host seat','worker',?2)", params![seat.to_string(), hull_core::Timestamp::now().to_string()]).unwrap();
    let run = RunId::new();
    fixture
        .store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    fixture
        .store
        .validate_project_target_for_run_owner(fixture.target, (run, AttemptId::FIRST, seat))
        .unwrap();
}

#[test]
fn active_work_requires_a_live_source_owner_and_active_target() {
    let fixture = Fixture::new();
    let page = fixture
        .store
        .active_project_work_page(fixture.target, None, 1, fixture.caller())
        .unwrap();
    assert_eq!(page.items[0].task, fixture.task);
    assert!(matches!(
        fixture.store.active_project_work_page(
            fixture.target,
            None,
            1,
            (fixture.run, AttemptId::FIRST, SeatId::new())
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        fixture.store.active_project_work_page(
            fixture.target,
            None,
            1,
            (fixture.run, AttemptId::FIRST.next().unwrap(), fixture.owner)
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(ProjectId::new(), None, 1, fixture.caller()),
        Err(StoreError::ProjectNotFound)
    ));
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 0, fixture.caller()),
        Err(StoreError::LimitExceeded)
    ));
    fixture
        .store
        .finish_run(fixture.run, RunState::Completed, fixture.owner, None)
        .unwrap();
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller()),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn active_work_rejects_archived_target_even_for_a_live_owner() {
    let fixture = Fixture::new();
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE projects SET archived_at='2026-01-01T00:00:00Z' WHERE id=?1",
            [fixture.target.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller()),
        Err(StoreError::ProjectNotFound)
    ));
}

#[test]
fn active_work_rejects_source_seat_that_left_its_run_project() {
    let fixture = Fixture::new();
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE seats SET project_id=?1 WHERE id=?2",
            params![fixture.target.to_string(), fixture.owner.to_string()],
        )
        .unwrap();
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller()),
        Err(StoreError::SeatNotFound)
    ));
}

#[test]
fn active_work_allows_any_live_project_free_seat_not_only_hull() {
    let fixture = Fixture::new();
    let seat = SeatId::new();
    let connection = rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
    connection.execute("INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Other host seat','worker',?2)", params![seat.to_string(), hull_core::Timestamp::now().to_string()]).unwrap();
    let run = RunId::new();
    fixture
        .store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let page = fixture
        .store
        .active_project_work_page(fixture.target, None, 1, (run, AttemptId::FIRST, seat))
        .unwrap();
    assert_eq!(page.items[0].task, fixture.task);
}

fn start_snapshot_writer(fixture: &Fixture) -> std::thread::JoinHandle<()> {
    let path = fixture.root.path().join("store.sqlite");
    let (ready, wait) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let target = fixture.target;
    let run = fixture.run;
    let writer = std::thread::spawn(move || {
        let mut connection = rusqlite::Connection::open(path).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .execute(
                "UPDATE runs SET state='completed' WHERE id=?1",
                [run.to_string()],
            )
            .unwrap();
        transaction
            .execute(
                "UPDATE projects SET archived_at='2026-01-01T00:00:00Z' WHERE id=?1",
                [target.to_string()],
            )
            .unwrap();
        transaction.commit().unwrap();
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
                            table_name: "projects",
                            column_name: "archived_at"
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
    writer
}

#[test]
fn target_validation_observes_source_and_project_in_one_snapshot() {
    let fixture = Fixture::new();
    let writer = start_snapshot_writer(&fixture);
    fixture
        .store
        .validate_project_target_for_run_owner(fixture.target, fixture.caller())
        .unwrap();
    writer.join().unwrap();
    fixture
        .store
        .with_connection(|connection| {
            connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        fixture
            .store
            .validate_project_target_for_run_owner(fixture.target, fixture.caller()),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn active_work_authority_and_target_visibility_share_one_snapshot() {
    let fixture = Fixture::new();
    let writer = start_snapshot_writer(&fixture);
    let page = fixture
        .store
        .active_project_work_page(fixture.target, None, 1, fixture.caller())
        .unwrap();
    writer.join().unwrap();
    fixture
        .store
        .with_connection(|connection| {
            connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(page.items[0].task, fixture.task);
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller()),
        Err(StoreError::InvalidTransition)
    ));
}
