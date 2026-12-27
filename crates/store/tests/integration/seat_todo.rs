use crate::{create_project, new_run, seat, start_work, team};
use hull_core::{
    Actor, AttemptId, ProjectId, RunId, RunState, RunTarget, SeatId, TaskId, TodoItem, TodoItemId,
    TodoPlanContent, TodoStatus,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};

fn active_run(store: &Store, project: ProjectId, seat: SeatId) -> RunId {
    start_work(store, project, seat).1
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
    let (directory, store, project, worker) = team();
    let foreign_project = create_project(&store, directory.path());
    let foreign_seat = seat(&store, foreign_project, "Foreign");
    let lead = SeatId::new();
    store.ensure_project_lead(project, lead, None).unwrap();
    let lead_run = active_run(&store, project, lead);
    let plan = store
        .get_seat_todo_plan_page_for_run_owner(lead_run, AttemptId::FIRST, lead, worker, None)
        .unwrap();
    assert_eq!(plan.project, Some(project));
    assert_eq!(plan.seat, worker);
    assert!(plan.items.is_empty());
    assert_eq!(plan.total_items, 0);
    assert!(plan.next_cursor.is_none());
    let foreign_plan = store
        .get_seat_todo_plan_page_for_run_owner(lead_run, AttemptId::FIRST, lead, foreign_seat, None)
        .unwrap();
    assert_eq!(foreign_plan.project, Some(foreign_project));
    assert_eq!(foreign_plan.seat, foreign_seat);
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            lead_run,
            AttemptId::FIRST,
            lead,
            SeatId::new(),
            None,
        ),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    let worker_run = active_run(&store, project, worker);
    let lead_plan = store
        .get_seat_todo_plan_page_for_run_owner(worker_run, AttemptId::FIRST, worker, lead, None)
        .unwrap();
    assert_eq!(lead_plan.project, Some(project));
    assert_eq!(lead_plan.seat, lead);
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(
            worker_run,
            AttemptId::FIRST,
            lead,
            worker,
            None,
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
}

#[test]
fn concurrent_seat_edits_conflict_without_losing_the_winner() {
    let (_directory, store, project, first) = team();
    let second = seat(&store, project, "Second");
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
                attempt: AttemptId::FIRST,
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
        .get_seat_todo_plan_page(Actor::Seat(first), &[], Some(project), first, None)
        .unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.items.len(), 1);
    assert!(
        saved.items[0].title == first.to_string() || saved.items[0].title == second.to_string()
    );
}

#[test]
fn stale_attempt_and_missing_target_leave_the_todo_plan_unchanged() {
    let (_directory, store, project, first) = team();
    let first_run = active_run(&store, project, first);
    let (new_item_ids, content) = new_items(vec![in_progress_todo("Keep".into())]);
    store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat: first,
            run: first_run,
            attempt: AttemptId::FIRST,
            owner: first,
            expected_revision: 0,
            new_item_ids,
            content,
        })
        .unwrap();
    let saved = store
        .get_seat_todo_plan_page(Actor::Seat(first), &[], Some(project), first, None)
        .unwrap();
    let stale = AttemptId::FIRST.next().unwrap();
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
            attempt: AttemptId::FIRST,
            seat: SeatId::new(),
            ..attempt
        }),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert_eq!(
        store
            .get_seat_todo_plan_page(Actor::Seat(first), &[], Some(project), first, None)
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
            AttemptId::FIRST,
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
    let store = crate::open_store(&directory);
    let hull = store.hull_seat_id();
    let run = RunId::new();
    crate::begin_run(&store, run, RunTarget::Host, hull);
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
        attempt: AttemptId::FIRST,
        owner: hull,
        expected_revision: 0,
        new_item_ids,
        content,
    }
}

#[test]
fn archived_target_rejects_edits_and_remains_unchanged_after_restore() {
    let (directory, store, hull, run) = host_plan_fixture();
    let project = create_project(&store, directory.path());
    let worker = seat(&store, project, "Worker");
    let saved = store
        .replace_seat_todo_plan(host_plan_write(worker, hull, run, "Worker plan"))
        .unwrap();
    store.set_project_archived(project, true).unwrap();
    assert!(matches!(
        store.get_seat_todo_plan_page_for_run_owner(run, AttemptId::FIRST, hull, worker, None,),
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
        .get_seat_todo_plan_page_for_run_owner(run, AttemptId::FIRST, hull, worker, None)
        .unwrap();
    assert_eq!(page.project, saved.project);
    assert_eq!(page.seat, saved.seat);
    assert_eq!(page.revision, saved.revision);
    assert_eq!(page.items, saved.items);
    assert_eq!(page.total_items, u64::try_from(saved.items.len()).unwrap());
}

#[test]
fn partial_todo_update_keeps_unmentioned_items_and_rejects_stale_or_unknown_ids() {
    let (_directory, store, seat, run) = host_plan_fixture();
    let items = (0..9)
        .map(|index| in_progress_todo(format!("Step {index}")))
        .collect::<Vec<_>>();
    let (new_item_ids, content) = new_items(items);
    let write = ReplaceSeatTodoPlanInput {
        new_item_ids,
        content,
        ..host_plan_write(seat, seat, run, "")
    };
    let saved = store.replace_seat_todo_plan(write).unwrap();
    let (new_item_ids, content) = new_items(vec![in_progress_todo("Added".into())]);
    let update = ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: AttemptId::FIRST,
        owner: seat,
        expected_revision: saved.revision,
        new_item_ids,
        content,
    };
    let mut patch = hull_core::TodoItemPatch {
        id: saved.items[8].id,
        title: None,
        status: Some(TodoStatus::Completed),
        blocked_reason: None,
    };
    let updated = store
        .update_seat_todo_plan(update.clone(), vec![patch.clone()])
        .unwrap();
    assert_eq!(updated.items.len(), 10);
    assert_eq!(updated.items[8].status, TodoStatus::Completed);
    assert_eq!(updated.items[8].title, saved.items[8].title);
    assert_eq!(updated.items[..8], saved.items[..8]);
    assert_eq!(updated.items[9].title, "Added");
    assert!(matches!(
        store.update_seat_todo_plan(update.clone(), vec![patch.clone()]),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    patch.id = TodoItemId::new();
    let unknown = store.update_seat_todo_plan(
        ReplaceSeatTodoPlanInput {
            expected_revision: updated.revision,
            ..update
        },
        vec![patch],
    );
    assert!(matches!(
        unknown.as_ref(),
        Err(StoreError::Caused { context, .. })
            if matches!(context.as_ref(), StoreError::Todo(hull_store::TodoErrorKind::InvalidPlan))
    ));
    let read = |cursor| {
        store
            .get_seat_todo_plan_page(Actor::Seat(seat), &[], None, seat, cursor)
            .unwrap()
    };
    let first = read(None);
    let rest = read(first.next_cursor);
    assert_eq!(first.revision, updated.revision);
    assert_eq!([first.items, rest.items].concat(), updated.items);
}

#[test]
fn todo_plan_continues_only_its_task_or_the_host_run_a_wake_resumes() {
    let (_directory, store, project, seat) = team();

    let task = TaskId::new();
    store.create_task(project, task, "Original", seat).unwrap();
    let original_run = RunId::new();
    crate::begin_run(
        &store,
        original_run,
        RunTarget::Project { project, task },
        seat,
    );
    store
        .replace_seat_todo_plan(host_plan_write(
            seat,
            seat,
            original_run,
            "Continue original work",
        ))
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
            .continuing_owner_todo_plan(continuation, AttemptId::FIRST, seat)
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
            .continuing_owner_todo_plan(fresh_run, AttemptId::FIRST, seat)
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
    store.reserve_command(None, source_run, "build").unwrap();
    store
        .finish_run(source_run, RunState::Completed, hull, None)
        .unwrap();
    let context = r#"{"kind":"shell_completion","results":[{"result":{"task_id":"build"}}]}"#;
    store
        .finish_commands(hull, source_run, &["build".into()], context)
        .unwrap();
    let queued = store.ready_continuations().unwrap().remove(0);
    let resumed = new_run(RunTarget::Host, hull);
    let resumed_run = resumed.id;
    store
        .admit_generate(
            &resumed,
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: queued.user_message.as_ref(),
                pending_message: Some(&queued),
                ..hull_store::GenerateAdmissionOptions::default()
            },
        )
        .unwrap();
    assert!(
        store
            .continuing_owner_todo_plan(resumed_run, AttemptId::FIRST, hull)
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
            .continuing_owner_todo_plan(fresh_host_run, AttemptId::FIRST, hull)
            .unwrap()
            .is_none()
    );
}
