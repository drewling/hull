use hull_core::{
    Actor, ProjectId, RunId, RunState, RunTarget, SeatId, TaskId, TodoItem, TodoItemId,
    TodoPlanContent, TodoStatus,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};

fn active_run(store: &Store, project: ProjectId, seat: SeatId) -> RunId {
    let task = TaskId::new();
    store.create_task(project, task, "Work", seat).unwrap();
    let run = RunId::new();
    crate::begin_run(
        store,
        run,
        hull_core::RunTarget::Project { project, task },
        seat,
    );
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

/// A plan of new items with the IDs Runtime allocates for them.
fn new_items(items: Vec<TodoItem>) -> (Vec<TodoItemId>, TodoPlanContent) {
    (
        items.iter().map(|item| item.id).collect(),
        TodoPlanContent { items },
    )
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
            let (new_item_ids, content) = new_items(vec![in_progress_todo(owner.to_string())]);
            store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
                seat: first,
                run,
                attempt: hull_core::AttemptId::FIRST,
                owner,
                expected_revision: 0,
                new_item_ids,
                content,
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
    let (new_item_ids, content) = new_items(vec![in_progress_todo("Keep".into())]);
    store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat: first,
            run: first_run,
            attempt: hull_core::AttemptId::FIRST,
            owner: first,
            expected_revision: 0,
            new_item_ids,
            content,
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
        new_item_ids: Vec::new(),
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
    crate::begin_run(&store, run, hull_core::RunTarget::Host, hull);
    (directory, store, hull, run)
}

fn host_plan_write(
    seat: SeatId,
    hull: SeatId,
    run: RunId,
    title: &str,
) -> ReplaceSeatTodoPlanInput {
    let (new_item_ids, content) = new_items(vec![in_progress_todo(title.into())]);
    ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: hull,
        expected_revision: 0,
        new_item_ids,
        content,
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

#[test]
fn partial_todo_update_keeps_unmentioned_items_and_rejects_stale_or_unknown_ids() {
    let (directory, store, seat, run) = host_plan_fixture();
    let items = (0..9)
        .map(|index| in_progress_todo(format!("Step {index}")))
        .collect::<Vec<_>>();
    let (new_item_ids, content) = new_items(items);
    let saved = store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner: seat,
            expected_revision: 0,
            new_item_ids,
            content,
        })
        .unwrap();
    let mut ninth = saved.items[8].clone();
    ninth.status = TodoStatus::Completed;
    let update = ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: seat,
        expected_revision: saved.revision,
        new_item_ids: Vec::new(),
        content: TodoPlanContent { items: vec![ninth] },
    };
    let updated = store.update_seat_todo_plan(update.clone()).unwrap();
    assert_eq!(updated.items.len(), 9);
    assert_eq!(updated.items[8].status, TodoStatus::Completed);
    assert_eq!(updated.items[0], saved.items[0]);
    assert!(matches!(
        store.update_seat_todo_plan(update),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let mut unknown = updated.items[0].clone();
    unknown.id = TodoItemId::new();
    let unknown = store.update_seat_todo_plan(ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: seat,
        expected_revision: updated.revision,
        new_item_ids: Vec::new(),
        content: TodoPlanContent {
            items: vec![unknown],
        },
    });
    assert!(
        matches!(
            unknown.as_ref(),
            Err(StoreError::Caused { context, .. })
                if matches!(context.as_ref(), StoreError::Todo(hull_store::TodoErrorKind::InvalidPlan))
        ),
        "unexpected unknown-item result: {unknown:?}"
    );
    let new_id = TodoItemId::new();
    let input = ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: seat,
        expected_revision: updated.revision,
        new_item_ids: vec![new_id],
        content: TodoPlanContent { items: vec![] },
    };
    let patches = vec![
        hull_core::TodoItemPatch {
            id: updated.items[0].id,
            title: None,
            status: Some(TodoStatus::Completed),
            blocked_reason: None,
        },
        hull_core::TodoItemPatch {
            id: new_id,
            title: Some("Added".into()),
            status: Some(TodoStatus::Pending),
            blocked_reason: None,
        },
    ];
    let patched = store
        .patch_seat_todo_plan(input.clone(), patches.clone())
        .unwrap();
    assert_eq!(patched.items[0].title, updated.items[0].title);
    assert_eq!(patched.items[0].status, TodoStatus::Completed);
    assert_eq!(patched.items[1], updated.items[1]);
    assert_eq!(patched.items.last().unwrap().title, "Added");
    assert!(matches!(
        store.patch_seat_todo_plan(input, patches),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    drop(directory);
}

#[test]
fn todo_plan_continues_only_its_task_or_the_host_run_a_wake_resumes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Plans", directory.path())
        .unwrap();
    store.create_seat(project, seat, "Seat", "worker").unwrap();

    let task = TaskId::new();
    store.create_task(project, task, "Original", seat).unwrap();
    let original_run = RunId::new();
    crate::begin_run(
        &store,
        original_run,
        RunTarget::Project { project, task },
        seat,
    );
    let (new_item_ids, content) =
        new_items(vec![in_progress_todo("Continue original work".into())]);
    store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat,
            run: original_run,
            attempt: hull_core::AttemptId::FIRST,
            owner: seat,
            expected_revision: 0,
            new_item_ids,
            content,
        })
        .unwrap();
    store
        .finish_run(original_run, RunState::Completed, seat, None)
        .unwrap();

    let continuation = RunId::new();
    crate::begin_run(
        &store,
        continuation,
        RunTarget::Project { project, task },
        seat,
    );
    assert!(
        store
            .continuing_owner_todo_plan(continuation, hull_core::AttemptId::FIRST, seat)
            .unwrap()
            .is_some()
    );
    store
        .finish_run(continuation, RunState::Completed, seat, None)
        .unwrap();

    let fresh_task = TaskId::new();
    store
        .create_task(project, fresh_task, "Unrelated", seat)
        .unwrap();
    let fresh_run = RunId::new();
    crate::begin_run(
        &store,
        fresh_run,
        RunTarget::Project {
            project,
            task: fresh_task,
        },
        seat,
    );
    assert!(
        store
            .continuing_owner_todo_plan(fresh_run, hull_core::AttemptId::FIRST, seat)
            .unwrap()
            .is_none()
    );

    // A completed host turn's shell wake resumes its plan only in the run it admits.
    let hull = store.hull_seat_id();
    let source_run = RunId::new();
    crate::begin_run(&store, source_run, RunTarget::Host, hull);
    store
        .replace_seat_todo_plan(host_plan_write(hull, hull, source_run, "Resume host work"))
        .unwrap();
    store
        .reserve_shell_completion_wake(None, None, hull, source_run, "build")
        .unwrap();
    store
        .finish_run(source_run, RunState::Completed, hull, None)
        .unwrap();
    let context = r#"{"kind":"shell_completion","results":[]}"#;
    store
        .create_shell_completion_wake_batch(None, hull, source_run, &["build".into()], context)
        .unwrap();
    let wake = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap()
        .wakes[0]
        .id;
    let resumed_run = RunId::new();
    store
        .admit_generate(
            &hull_store::NewRun {
                id: resumed_run,
                target: RunTarget::Host,
                seat: hull,
                route_id: "route".into(),
                model: "model".into(),
            },
            hull_store::GenerateAdmissionOptions {
                wake: Some((wake, Some(context))),
                ..hull_store::GenerateAdmissionOptions::default()
            },
        )
        .unwrap();
    assert!(
        store
            .continuing_owner_todo_plan(resumed_run, hull_core::AttemptId::FIRST, hull)
            .unwrap()
            .is_some()
    );
    store
        .finish_run(resumed_run, RunState::Completed, hull, None)
        .unwrap();
    let fresh_host_run = RunId::new();
    crate::begin_run(&store, fresh_host_run, RunTarget::Host, hull);
    assert!(
        store
            .continuing_owner_todo_plan(fresh_host_run, hull_core::AttemptId::FIRST, hull)
            .unwrap()
            .is_none()
    );
}
