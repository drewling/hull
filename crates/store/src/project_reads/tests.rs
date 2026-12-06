use super::*;
use crate::NewRun;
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
            store.create_project(project, folder, &path).unwrap();
        }
        let owner = SeatId::new();
        let source_task = TaskId::new();
        store
            .create_seat(source, owner, "Worker", "worker")
            .unwrap();
        store
            .create_task(source, source_task, "Source work", owner)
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
            .create_seat(target, target_owner, "Target", "worker")
            .unwrap();
        store
            .create_task(target, task, "Target work", target_owner)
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
fn targeted_project_requires_current_source_owner_and_active_project() {
    let fixture = Fixture::new();
    let validate = |project, caller| {
        fixture
            .store
            .validate_project_target_for_run_owner(project, caller)
    };
    let read_active = |project, caller| {
        fixture
            .store
            .active_project_work_page(project, None, 1, caller)
            .map(|_| ())
    };
    validate(fixture.target, fixture.caller()).unwrap();
    read_active(fixture.target, fixture.caller()).unwrap();
    let rejected = [
        (
            "different seat",
            (fixture.run, AttemptId::FIRST, SeatId::new()),
            (|result: &Result<(), StoreError>| {
                matches!(
                    result,
                    Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
                )
            }) as fn(&Result<(), StoreError>) -> bool,
        ),
        (
            "stale attempt",
            (fixture.run, AttemptId::FIRST.next().unwrap(), fixture.owner),
            |result: &Result<(), StoreError>| {
                matches!(
                    result,
                    Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
                )
            },
        ),
        (
            "missing run",
            (RunId::new(), AttemptId::FIRST, fixture.owner),
            |result: &Result<(), StoreError>| {
                matches!(result, Err(StoreError::Run(crate::RunErrorKind::NotFound)))
            },
        ),
    ];
    for (case, caller, expect_rejection) in rejected {
        let validation = validate(fixture.target, caller);
        let active_work = read_active(fixture.target, caller);
        assert!(
            expect_rejection(&validation),
            "target validation rejects {case}"
        );
        assert!(
            expect_rejection(&active_work),
            "active-work read rejects {case}"
        );
    }
    assert!(matches!(
        validate(ProjectId::new(), fixture.caller()),
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
    assert!(matches!(
        read_active(ProjectId::new(), fixture.caller()),
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 0, fixture.caller()),
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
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
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
    assert!(matches!(
        read_active(fixture.target, fixture.caller()),
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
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
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
    assert!(matches!(
        read_active(fixture.target, fixture.caller()),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn project_free_live_seat_can_select_a_project_and_read_its_work() {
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
    let page = fixture
        .store
        .active_project_work_page(fixture.target, None, 1, (run, AttemptId::FIRST, seat))
        .unwrap();
    assert_eq!(page.items[0].task, fixture.task);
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
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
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
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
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
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}
