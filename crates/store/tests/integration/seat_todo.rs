use hull_core::{
    Actor, CommandId, ProjectId, RunId, SeatId, TaskId, TodoItem, TodoItemId, TodoPlanContent,
    TodoStatus,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};

fn active_run(store: &Store, project: ProjectId, seat: SeatId) -> RunId {
    let task = TaskId::new();
    store
        .create_task(CommandId::new(), project, task, "Work", seat)
        .unwrap();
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
fn seat_todo_plan_survives_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Todos",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "builder")
        .unwrap();
    let initial = store
        .get_seat_todo_plan(Actor::Seat(seat), &[], Some(project), seat)
        .unwrap();
    assert_eq!(initial.revision, 0);
    assert!(initial.items.is_empty());
    let run = active_run(&store, project, seat);
    let input = ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: seat,
        expected_revision: 0,
        content: TodoPlanContent {
            items: vec![TodoItem {
                id: TodoItemId::new(),
                title: "Persist this work".into(),
                status: TodoStatus::InProgress,
                blocked_reason: None,
            }],
        },
    };
    let saved = store.replace_seat_todo_plan(input.clone()).unwrap();
    assert!(matches!(
        store.replace_seat_todo_plan(input),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        store
            .get_seat_todo_plan(Actor::Seat(seat), &[], Some(project), seat)
            .unwrap(),
        saved
    );
    let replace = |expected_revision, items| {
        store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner: seat,
            expected_revision,
            content: TodoPlanContent { items },
        })
    };
    let item = |status| TodoItem {
        id: TodoItemId::new(),
        title: "Work".into(),
        status,
        blocked_reason: None,
    };
    assert!(matches!(
        replace(saved.revision, vec![item(TodoStatus::Pending)]),
        Err(error) if error.is_kind(&StoreError::InvalidTodoPlan)
    ));
    let mut oversized = vec![item(TodoStatus::InProgress)];
    oversized.extend((0..20_000).map(|_| item(TodoStatus::Pending)));
    assert!(matches!(
        replace(saved.revision, oversized),
        Err(StoreError::TodoPlanTooLarge)
    ));
    assert!(matches!(
        replace(0, vec![item(TodoStatus::InProgress)]),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        store
            .get_seat_todo_plan(Actor::Seat(seat), &[], Some(project), seat)
            .unwrap(),
        saved
    );
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let restored = reopened
        .get_seat_todo_plan(Actor::Seat(seat), &[], Some(project), seat)
        .unwrap();
    assert_eq!(restored, saved);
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
        .create_project(CommandId::new(), project, "Lead plan", &project_root)
        .unwrap();
    store
        .create_project(
            CommandId::new(),
            foreign_project,
            "Foreign plan",
            &foreign_root,
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            foreign_project,
            foreign_seat,
            "Foreign",
            "worker",
        )
        .unwrap();
    store.ensure_project_lead(project, lead, None).unwrap();
    let lead_run = active_run(&store, project, lead);
    let plan = store
        .get_seat_todo_plan_for_run_owner(lead_run, hull_core::AttemptId::FIRST, lead, worker)
        .unwrap();
    assert_eq!(plan.seat, worker);
    assert_eq!(plan.items, [] as [hull_core::TodoItem; 0]);
    assert_eq!(
        store
            .get_seat_todo_plan_for_run_owner(
                lead_run,
                hull_core::AttemptId::FIRST,
                lead,
                foreign_seat
            )
            .unwrap()
            .project,
        Some(foreign_project)
    );
    assert!(matches!(
        store.get_seat_todo_plan_for_run_owner(
            lead_run,
            hull_core::AttemptId::FIRST,
            lead,
            SeatId::new()
        ),
        Err(StoreError::SeatNotFound)
    ));
    let worker_run = active_run(&store, project, worker);
    assert_eq!(
        store
            .get_seat_todo_plan_for_run_owner(worker_run, hull_core::AttemptId::FIRST, worker, lead)
            .unwrap()
            .seat,
        lead
    );
    assert!(matches!(
        store.get_seat_todo_plan_for_run_owner(
            worker_run,
            hull_core::AttemptId::FIRST,
            lead,
            worker
        ),
        Err(StoreError::WrongOwner)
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
        .create_project(CommandId::new(), project, "Shared", directory.path())
        .unwrap();
    for seat in [first, second] {
        store
            .create_seat(CommandId::new(), project, seat, "Seat", "worker")
            .unwrap();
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
        matches!(left, Err(StoreError::RevisionConflict))
            || matches!(right, Err(StoreError::RevisionConflict))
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
        .create_project(CommandId::new(), project, "Shared", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, first, "Seat", "worker")
        .unwrap();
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
        store.get_seat_todo_plan_for_run_owner(first_run, stale, first, first),
        Err(StoreError::WrongOwner)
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
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            attempt: hull_core::AttemptId::FIRST,
            seat: SeatId::new(),
            ..attempt
        }),
        Err(StoreError::SeatNotFound)
    ));
    assert_eq!(
        store
            .get_seat_todo_plan(Actor::Seat(first), &[], Some(project), first)
            .unwrap(),
        saved
    );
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
fn host_plan_survives_reopen() {
    let (directory, store, hull, run) = host_plan_fixture();
    let host = store
        .replace_seat_todo_plan(host_plan_write(hull, hull, run, "Host plan"))
        .unwrap();
    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    assert_eq!(reopened.hull_seat_id(), hull);
    assert_eq!(
        reopened
            .get_seat_todo_plan(Actor::Seat(hull), &[], None, hull)
            .unwrap(),
        host
    );
}

#[test]
fn archived_target_rejects_edits_and_remains_unchanged_after_restore() {
    let (directory, store, hull, run) = host_plan_fixture();
    let project = ProjectId::new();
    let worker = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Target", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    let saved = store
        .replace_seat_todo_plan(host_plan_write(worker, hull, run, "Worker plan"))
        .unwrap();
    store.set_project_archived(project, true).unwrap();
    assert!(matches!(
        store.get_seat_todo_plan_for_run_owner(run, hull_core::AttemptId::FIRST, hull, worker),
        Err(StoreError::SeatNotFound)
    ));
    let mut rejected = host_plan_write(worker, hull, run, "Must not save");
    rejected.expected_revision = saved.revision;
    assert!(matches!(
        store.replace_seat_todo_plan(rejected),
        Err(StoreError::SeatNotFound)
    ));
    store.set_project_archived(project, false).unwrap();
    assert_eq!(
        store
            .get_seat_todo_plan_for_run_owner(run, hull_core::AttemptId::FIRST, hull, worker)
            .unwrap(),
        saved
    );
}
