use hull_core::{
    Actor, ProjectId, RunId, SeatId, TaskId, TodoItem, TodoItemId, TodoPlanContent, TodoStatus,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};

fn active_run(store: &Store, project: ProjectId, seat: SeatId) -> RunId {
    let task = TaskId::new();
    store.create_task(project, task, "Work", seat).unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    run
}

fn in_progress_todo(title: String) -> TodoItem {
    TodoItem {
        id: TodoItemId::new(),
        title,
        status: TodoStatus::InProgress,
        blocked_reason: None,
    }
}

#[test]
fn project_member_plan_read_checks_run_owner_and_finds_target_seats() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let foreign_project = ProjectId::new();
    let worker = SeatId::new();
    let foreign_seat = SeatId::new();
    let lead = SeatId::new();
    let project_root = directory.path().join(format!("project-{project}"));
    let foreign_root = directory.path().join(format!("project-{foreign_project}"));
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&foreign_root).unwrap();
    store
        .create_project(project, "Lead plan", &project_root)
        .unwrap();
    store
        .create_project(foreign_project, "Foreign plan", &foreign_root)
        .unwrap();
    store
        .create_seat(project, worker, "Worker", "worker")
        .unwrap();
    store
        .create_seat(foreign_project, foreign_seat, "Foreign", "worker")
        .unwrap();
    store.ensure_project_lead(project, lead, None).unwrap();
    let lead_run = active_run(&store, project, lead);
    let plan = store
        .get_seat_todo_plan_page_for_run_owner(
            lead_run,
            hull_core::AttemptId::FIRST,
            lead,
            worker,
            None,
        )
        .unwrap();
    assert_eq!(plan.project, Some(project));
    assert_eq!(plan.seat, worker);
    assert!(plan.items.is_empty());
    assert_eq!(plan.total_items, 0);
    assert!(plan.next_cursor.is_none());
    let foreign_plan = store
        .get_seat_todo_plan_page_for_run_owner(
            lead_run,
            hull_core::AttemptId::FIRST,
            lead,
            foreign_seat,
            None,
        )
        .unwrap();
    assert_eq!(foreign_plan.project, Some(foreign_project));
    assert_eq!(foreign_plan.seat, foreign_seat);
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            lead_run,
            hull_core::AttemptId::FIRST,
            lead,
            SeatId::new(),
            None,
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    let worker_run = active_run(&store, project, worker);
    let lead_plan = store
        .get_seat_todo_plan_page_for_run_owner(
            worker_run,
            hull_core::AttemptId::FIRST,
            worker,
            lead,
            None,
        )
        .unwrap();
    assert_eq!(lead_plan.project, Some(project));
    assert_eq!(lead_plan.seat, lead);
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            worker_run,
            hull_core::AttemptId::FIRST,
            lead,
            worker,
            None,
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
}

#[test]
fn concurrent_seat_edits_conflict_without_losing_the_winner() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let first = SeatId::new();
    let second = SeatId::new();
    store
        .create_project(project, "Shared", directory.path())
        .unwrap();
    for seat in [first, second] {
        store.create_seat(project, seat, "Seat", "worker").unwrap();
    }
    let first_run = active_run(&store, project, first);
    let second_run = active_run(&store, project, second);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles = [(first, first_run), (second, second_run)].map(|(owner, run)| {
        let store = store.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            barrier.wait();
            store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
                seat: first,
                run,
                attempt: hull_core::AttemptId::FIRST,
                owner,
                expected_revision: 0,
                content: TodoPlanContent {
                    items: vec![in_progress_todo(owner.to_string())],
                },
            })
        })
    });
    let [left, right] = handles.map(|handle| handle.join().unwrap());
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    assert!(
        matches!(
            left,
            Err(StoreError::Command(
                hull_store::CommandErrorKind::RevisionConflict
            ))
        ) || matches!(
            right,
            Err(StoreError::Command(
                hull_store::CommandErrorKind::RevisionConflict
            ))
        )
    );
    let saved = store
        .get_seat_todo_plan(Actor::Seat(first), &[], Some(project), first)
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.items.len(), 1);
    assert!(
        saved.items[0].title == first.to_string() || saved.items[0].title == second.to_string()
    );
}

#[test]
fn stale_attempt_and_missing_target_leave_the_todo_plan_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let first = SeatId::new();
    store
        .create_project(project, "Shared", directory.path())
        .unwrap();
    store.create_seat(project, first, "Seat", "worker").unwrap();
    let first_run = active_run(&store, project, first);
    store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat: first,
            run: first_run,
            attempt: hull_core::AttemptId::FIRST,
            owner: first,
            expected_revision: 0,
            content: TodoPlanContent {
                items: vec![in_progress_todo("Keep".into())],
            },
        })
        .unwrap();
    let saved = store
        .get_seat_todo_plan(Actor::Seat(first), &[], Some(project), first)
        .unwrap();
    let stale = hull_core::AttemptId::FIRST.next().unwrap();
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(first_run, stale, first, first, None),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    let attempt = ReplaceSeatTodoPlanInput {
        seat: first,
        run: first_run,
        attempt: stale,
        owner: first,
        expected_revision: saved.revision,
        content: TodoPlanContent {
            items: saved.items.clone(),
        },
    };
    assert!(matches!(
        store.replace_seat_todo_plan(attempt.clone()),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    assert!(matches!(
        store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            attempt: hull_core::AttemptId::FIRST,
            seat: SeatId::new(),
            ..attempt
        }),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert_eq!(
        store
            .get_seat_todo_plan(Actor::Seat(first), &[], Some(project), first)
            .unwrap(),
        saved
    );
}

#[test]
fn corrupt_todo_plan_is_not_overwritten_by_a_stale_edit() {
    let (directory, store, seat, run) = host_plan_fixture();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE seats SET todo_revision=1, todo_items_json='[{}]' WHERE id=?1",
            [seat.to_string()],
        )
        .unwrap();

    assert!(matches!(
        store.replace_seat_todo_plan(host_plan_write(seat, seat, run, "Replacement")),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::Serialization(_)
        ))
    ));
    let wrong_scope = hull_core::TodoPlanCursor {
        project: None,
        seat: SeatId::new(),
        revision: 1,
        offset: 1,
    };
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            run,
            hull_core::AttemptId::FIRST,
            seat,
            seat,
            Some(wrong_scope)
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    let saved: (i64, String) = connection
        .query_row(
            "SELECT todo_revision, todo_items_json FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, (1, "[{}]".into()));
}

fn host_plan_fixture() -> (tempfile::TempDir, Store, SeatId, RunId) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let hull = store.hull_seat_id();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat: hull,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    (directory, store, hull, run)
}

fn host_plan_write(
    seat: SeatId,
    hull: SeatId,
    run: RunId,
    title: &str,
) -> ReplaceSeatTodoPlanInput {
    ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: hull,
        expected_revision: 0,
        content: TodoPlanContent {
            items: vec![TodoItem {
                id: TodoItemId::new(),
                title: title.into(),
                status: TodoStatus::InProgress,
                blocked_reason: None,
            }],
        },
    }
}

#[test]
fn archived_target_rejects_edits_and_remains_unchanged_after_restore() {
    let (directory, store, hull, run) = host_plan_fixture();
    let project = ProjectId::new();
    let worker = SeatId::new();
    store
        .create_project(project, "Target", directory.path())
        .unwrap();
    store
        .create_seat(project, worker, "Worker", "worker")
        .unwrap();
    let saved = store
        .replace_seat_todo_plan(host_plan_write(worker, hull, run, "Worker plan"))
        .unwrap();
    store.set_project_archived(project, true).unwrap();
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            run,
            hull_core::AttemptId::FIRST,
            hull,
            worker,
            None,
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    let mut rejected = host_plan_write(worker, hull, run, "Must not save");
    rejected.expected_revision = saved.revision;
    assert!(matches!(
        store.replace_seat_todo_plan(rejected),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    store.set_project_archived(project, false).unwrap();
    let page = store
        .get_seat_todo_plan_page_for_run_owner(run, hull_core::AttemptId::FIRST, hull, worker, None)
        .unwrap();
    assert_eq!(page.project, saved.project);
    assert_eq!(page.seat, saved.seat);
    assert_eq!(page.revision, saved.revision);
    assert_eq!(page.items, saved.items);
    assert_eq!(page.total_items, u64::try_from(saved.items.len()).unwrap());
}
