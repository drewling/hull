use super::*;
use crate::test_support::{add_seat, begin_run, commit_during_read, sql};
use hull_core::{RunState, RunTarget};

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
        let owner = add_seat(&store, source, "Worker");
        let source_task = TaskId::new();
        store
            .create_task(source, source_task, "Source work", owner)
            .unwrap();
        let run_target = RunTarget::Project {
            project: source,
            task: source_task,
        };
        let run = begin_run(&store, run_target, owner);
        let target_owner = add_seat(&store, target, "Target");
        let task = TaskId::new();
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
    // Both the validation and the active-work read refuse for the same reason.
    macro_rules! both_reject {
        ($project:expr, $caller:expr, $error:pat) => {
            assert!(matches!(validate($project, $caller), Err($error)));
            assert!(matches!(read_active($project, $caller), Err($error)));
        };
    }
    let caller = fixture.caller();
    validate(fixture.target, caller).unwrap();
    read_active(fixture.target, caller).unwrap();
    for wrong in [
        (fixture.run, AttemptId::FIRST, SeatId::new()),
        (fixture.run, AttemptId::FIRST.next().unwrap(), fixture.owner),
    ] {
        both_reject!(
            fixture.target,
            wrong,
            StoreError::Work(crate::WorkErrorKind::WrongOwner)
        );
    }
    both_reject!(
        fixture.target,
        (RunId::new(), AttemptId::FIRST, fixture.owner),
        StoreError::Run(crate::RunErrorKind::NotFound)
    );
    both_reject!(
        ProjectId::new(),
        caller,
        StoreError::Project(crate::ProjectErrorKind::NotFound)
    );
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 0, caller),
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    ));
    let archive = |at: Option<&str>| {
        sql(
            &fixture.store,
            "UPDATE projects SET archived_at=?2 WHERE id=?1",
            params![fixture.target.to_string(), at],
        );
    };
    archive(Some("2026-01-01T00:00:00Z"));
    both_reject!(
        fixture.target,
        caller,
        StoreError::Project(crate::ProjectErrorKind::NotFound)
    );
    archive(None);
    fixture
        .store
        .finish_run(fixture.run, RunState::Completed, fixture.owner, None)
        .unwrap();
    both_reject!(
        fixture.target,
        caller,
        StoreError::Run(crate::RunErrorKind::InvalidTransition)
    );
}

#[test]
fn project_free_live_seat_can_select_a_project_and_read_its_work() {
    let fixture = Fixture::new();
    let seat = SeatId::new();
    sql(
        &fixture.store,
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Host seat','worker',?2)",
        params![seat.to_string(), hull_core::Timestamp::now().to_string()],
    );
    let run = begin_run(&fixture.store, RunTarget::Host, seat);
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
    sql(
        &fixture.store,
        "UPDATE seats SET project_id=?1 WHERE id=?2",
        params![fixture.target.to_string(), fixture.owner.to_string()],
    );
    assert!(matches!(
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller()),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
}

/// Ends the caller's run and archives the target while the first read is under way.
fn end_authority_during_read(fixture: &Fixture) -> impl FnOnce() {
    let (run, target) = (fixture.run, fixture.target);
    commit_during_read(
        &fixture.store,
        fixture.root.path().join("store.sqlite"),
        ("projects", "archived_at"),
        move |transaction| {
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
        },
    )
}

#[test]
fn target_validation_observes_source_and_project_in_one_snapshot() {
    let fixture = Fixture::new();
    let finish_write = end_authority_during_read(&fixture);
    let validate = || {
        fixture
            .store
            .validate_project_target_for_run_owner(fixture.target, fixture.caller())
    };
    validate().unwrap();
    finish_write();
    assert!(matches!(
        validate(),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn active_work_authority_and_target_visibility_share_one_snapshot() {
    let fixture = Fixture::new();
    let finish_write = end_authority_during_read(&fixture);
    let read = || {
        fixture
            .store
            .active_project_work_page(fixture.target, None, 1, fixture.caller())
    };
    let page = read().unwrap();
    finish_write();
    assert_eq!(page.items[0].task, fixture.task);
    assert!(matches!(
        read(),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}
