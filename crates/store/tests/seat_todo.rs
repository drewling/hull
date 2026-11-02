use hull_core::{
    Actor, CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunContext, RunId,
    Scope, SeatId, SourceRevision, TaskId, Timestamp, TodoItem, TodoItemId, TodoPlanContent,
    TodoStatus,
};
use hull_store::{ReplaceSeatTodoPlanInput, Store, StoreError};
use tempfile::TempDir;

struct Fixture {
    _directory: TempDir,
    database: std::path::PathBuf,
    store: Store,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    fence: OwnerFence,
    operation: hull_store::ProjectOperationPermit,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Todos")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "builder")
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "todo-test-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Build the feature",
            hull_core::QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![SourceRevision::new(
                    ProjectRelativePath::new("instructions.md").unwrap(),
                    ContentHash::sha256(b"todo fixture"),
                )],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    Fixture {
        _directory: directory,
        database,
        store,
        project,
        seat,
        run,
        fence,
        operation,
    }
}

fn item(title: &str, status: TodoStatus) -> TodoItem {
    TodoItem {
        id: TodoItemId::new(),
        title: title.to_owned(),
        status,
        blocked_reason: None,
    }
}

fn replace(
    fixture: &Fixture,
    command_id: CommandId,
    expected_revision: u64,
    content: TodoPlanContent,
) -> Result<hull_store::SeatTodoPlanCommit, StoreError> {
    fixture
        .store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            command_id,
            project: fixture.project,
            seat: fixture.seat,
            run: fixture.run,
            actor: Actor::Seat(fixture.seat),
            fence: fixture.fence,
            expected_revision,
            content,
        })
}

#[test]
fn project_lead_plan_read_is_fenced_and_hides_foreign_target_existence() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("lead-plan.sqlite")).unwrap();
    let project = ProjectId::new();
    let foreign_project = ProjectId::new();
    let worker = SeatId::new();
    let foreign_seat = SeatId::new();
    let lead = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Lead plan")
        .unwrap();
    store
        .create_project(CommandId::new(), foreign_project, "Foreign plan")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            foreign_project,
            foreign_seat,
            "Foreign worker",
            "worker",
        )
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();

    // Keep this permit alive; dropping it requires recovery before the worker run.
    let (lead_run, lead_fence, _lead_operation) =
        active_run(&store, project, lead, "lead-plan-test", "Read team plan");

    let plan = store
        .get_seat_todo_plan_for_project_lead(lead_run, lead_fence, project, worker)
        .unwrap();
    assert_eq!(plan.project, project);
    assert_eq!(plan.seat, worker);
    assert_eq!(plan.items, Vec::new());

    let foreign_error = store
        .get_seat_todo_plan_for_project_lead(lead_run, lead_fence, project, foreign_seat)
        .unwrap_err();
    let missing_error = store
        .get_seat_todo_plan_for_project_lead(lead_run, lead_fence, project, SeatId::new())
        .unwrap_err();
    assert!(matches!(foreign_error, StoreError::SeatNotFound));
    assert!(matches!(missing_error, StoreError::SeatNotFound));

    let (worker_run, worker_fence, _worker_operation) = active_run(
        &store,
        project,
        worker,
        "worker-plan-test",
        "Attempt lead read",
    );
    assert!(matches!(
        store.get_seat_todo_plan_for_project_lead(worker_run, worker_fence, project, worker),
        Err(StoreError::TodoNotAuthorized)
    ));
}

fn active_run(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    owner: &str,
    title: &str,
) -> (RunId, OwnerFence, hull_store::ProjectOperationPermit) {
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            owner,
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            title,
            hull_core::QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![SourceRevision::new(
                    ProjectRelativePath::new("instructions.md").unwrap(),
                    ContentHash::sha256(title.as_bytes()),
                )],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    (run, fence, operation)
}

#[test]
fn store_rejects_unfinished_todo_plan_without_exactly_one_active_item() {
    let fixture = fixture();
    let initial = fixture
        .store
        .get_seat_todo_plan(
            Actor::Seat(fixture.seat),
            &[],
            fixture.project,
            fixture.seat,
        )
        .unwrap();
    let invalid = TodoPlanContent {
        items: vec![item("Not started", TodoStatus::Pending)],
    };

    assert!(matches!(
        replace(&fixture, CommandId::new(), initial.revision, invalid),
        Err(error) if error.is_kind(&StoreError::InvalidTodoPlan)
    ));
    assert_eq!(
        fixture
            .store
            .get_seat_todo_plan(
                Actor::Seat(fixture.seat),
                &[],
                fixture.project,
                fixture.seat
            )
            .unwrap(),
        initial
    );
}

#[test]
fn store_rejects_oversized_todo_plan_without_changing_the_saved_revision() {
    let fixture = fixture();
    let initial = fixture
        .store
        .get_seat_todo_plan(
            Actor::Seat(fixture.seat),
            &[],
            fixture.project,
            fixture.seat,
        )
        .unwrap();
    let mut items = vec![item("Current item", TodoStatus::InProgress)];
    items.extend((0..12_000).map(|_| item("Saved step", TodoStatus::Pending)));

    assert!(matches!(
        replace(
            &fixture,
            CommandId::new(),
            initial.revision,
            TodoPlanContent { items }
        ),
        Err(StoreError::TodoPlanTooLarge)
    ));
    assert_eq!(
        fixture
            .store
            .get_seat_todo_plan(
                Actor::Seat(fixture.seat),
                &[],
                fixture.project,
                fixture.seat
            )
            .unwrap(),
        initial
    );
}

#[test]
fn bulk_user_todo_read_preserves_order_defaults_and_project_isolation() {
    let fixture = fixture();
    let second_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            fixture.project,
            second_seat,
            "Reviewer",
            "reviewer",
        )
        .unwrap();
    let other_project = ProjectId::new();
    fixture
        .store
        .create_project(CommandId::new(), other_project, "Other")
        .unwrap();
    let foreign_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            other_project,
            foreign_seat,
            "Foreign",
            "foreign",
        )
        .unwrap();
    let expected = replace(
        &fixture,
        CommandId::new(),
        0,
        TodoPlanContent {
            items: vec![item("Current item", TodoStatus::InProgress)],
        },
    )
    .unwrap()
    .plan;

    let plans = fixture
        .store
        .get_seat_todo_plans_for_user(
            &[fixture.project],
            fixture.project,
            &[fixture.seat, second_seat, foreign_seat, fixture.seat],
        )
        .unwrap();

    assert_eq!(plans.len(), 4);
    assert_eq!(plans[0].as_ref().unwrap(), &expected);
    assert_eq!(plans[1].as_ref().unwrap().seat, second_seat);
    assert_eq!(plans[1].as_ref().unwrap().revision, 0);
    assert_eq!(plans[1].as_ref().unwrap().items, Vec::new());
    assert!(matches!(&plans[2], Err(error) if error.is_kind(&StoreError::SeatNotFound)));
    assert_eq!(plans[3].as_ref().unwrap(), &expected);
    assert!(matches!(
        fixture
            .store
            .get_seat_todo_plans_for_user(&[fixture.project], other_project, &[foreign_seat]),
        Err(error) if error.is_kind(&StoreError::TodoNotAuthorized)
    ));
}

#[test]
fn bulk_todo_read_keeps_malformed_revision_error_local() {
    let fixture = fixture();
    let valid_seat = SeatId::new();
    fixture
        .store
        .create_seat(
            CommandId::new(),
            fixture.project,
            valid_seat,
            "Reviewer",
            "reviewer",
        )
        .unwrap();
    replace(
        &fixture,
        CommandId::new(),
        0,
        TodoPlanContent {
            items: vec![item("Malformed row", TodoStatus::InProgress)],
        },
    )
    .unwrap();
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    connection
        .execute(
            "UPDATE seat_todo_plans SET revision='not-an-integer'
             WHERE project_id=?1 AND seat_id=?2",
            rusqlite::params![fixture.project.to_string(), fixture.seat.to_string()],
        )
        .unwrap();

    let plans = fixture
        .store
        .get_seat_todo_plans_for_user(
            &[fixture.project],
            fixture.project,
            &[fixture.seat, valid_seat],
        )
        .unwrap();

    assert_eq!(plans.len(), 2);
    assert!(matches!(plans[0], Err(StoreError::Sqlite(_))));
    assert_eq!(plans[1].as_ref().unwrap().seat, valid_seat);
    assert_eq!(plans[1].as_ref().unwrap().revision, 0);
    assert_eq!(plans[1].as_ref().unwrap().items, Vec::new());
}

#[test]
fn seat_todo_plan_survives_reopen_and_exact_retry_returns_current_projection() {
    let fixture = fixture();
    let command = CommandId::new();
    let content = TodoPlanContent {
        items: vec![
            item("Persist this work", TodoStatus::InProgress),
            item("Then verify it", TodoStatus::Pending),
        ],
    };
    let first = replace(&fixture, command, 0, content.clone()).unwrap();
    assert_eq!(first.plan.revision, 1);

    let later = replace(
        &fixture,
        CommandId::new(),
        1,
        TodoPlanContent {
            items: vec![item("Persist this work", TodoStatus::Completed)],
        },
    )
    .unwrap();
    assert_eq!(later.plan.revision, 2);

    let replay = replace(&fixture, command, 0, content).unwrap();
    assert_eq!(replay.receipt, first.receipt);
    assert_eq!(replay.plan, later.plan);
    drop(fixture.operation);
    drop(fixture.store);

    let reopened = Store::open(&fixture.database).unwrap();
    let restored = reopened
        .get_seat_todo_plan(
            Actor::Seat(fixture.seat),
            &[],
            fixture.project,
            fixture.seat,
        )
        .unwrap();
    assert_eq!(restored, later.plan);
}

#[test]
fn large_seat_todo_plan_survives_reopen_and_rejects_a_stale_replacement() {
    let fixture = fixture();
    let mut items = vec![item("Active work", TodoStatus::InProgress)];
    items.extend((0..100).map(|index| item(&format!("Saved step {index}"), TodoStatus::Pending)));
    let content = TodoPlanContent { items };
    let saved = replace(&fixture, CommandId::new(), 0, content.clone())
        .unwrap()
        .plan;
    assert_eq!(saved.items.len(), 101);

    assert!(matches!(
        replace(&fixture, CommandId::new(), 0, content),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        fixture
            .store
            .get_seat_todo_plan(
                Actor::Seat(fixture.seat),
                &[],
                fixture.project,
                fixture.seat,
            )
            .unwrap(),
        saved
    );

    drop(fixture.operation);
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let restored = reopened
        .get_seat_todo_plan(
            Actor::Seat(fixture.seat),
            &[],
            fixture.project,
            fixture.seat,
        )
        .unwrap();
    assert_eq!(restored, saved);
}

#[test]
fn stale_todo_replacement_cannot_erase_a_newer_plan() {
    let fixture = fixture();
    let current = replace(
        &fixture,
        CommandId::new(),
        0,
        TodoPlanContent {
            items: vec![item("Current work", TodoStatus::InProgress)],
        },
    )
    .unwrap()
    .plan;
    let stale = TodoPlanContent {
        items: vec![item("Stale work", TodoStatus::InProgress)],
    };

    assert!(matches!(
        replace(&fixture, CommandId::new(), 0, stale),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        fixture
            .store
            .get_seat_todo_plan(
                Actor::Seat(fixture.seat),
                &[],
                fixture.project,
                fixture.seat
            )
            .unwrap(),
        current
    );
}
