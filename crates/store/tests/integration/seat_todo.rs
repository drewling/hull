use hull_core::{
    Actor, CommandId, DomainEvent, EventCursor, ProjectId, RunId, SeatId, TaskId, TodoItem,
    TodoItemId, TodoPlanContent, TodoStatus,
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
        .get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
        .unwrap();
    assert_eq!(initial.revision, 0);
    assert!(initial.items.is_empty());
    let run = active_run(&store, project, seat);
    let commit = store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            command_id: CommandId::new(),
            project,
            seat,
            run,
            actor: Actor::Seat(seat),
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
        })
        .unwrap();
    let saved = commit.plan;
    let cursor = commit.receipt.last_cursor.unwrap();
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(events.events.iter().any(|event| {
        event.cursor == cursor
            && matches!(&event.event, DomainEvent::SeatTodoPlanReplaced { plan } if plan == &saved)
    }));
    let replace = |expected_revision, items| {
        store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            command_id: CommandId::new(),
            project,
            seat,
            run,
            actor: Actor::Seat(seat),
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
            .get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
            .unwrap(),
        saved
    );
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let restored = reopened
        .get_seat_todo_plan(Actor::Seat(seat), &[], project, seat)
        .unwrap();
    assert_eq!(restored, saved);
}

#[test]
fn project_member_plan_read_checks_run_owner_and_hides_foreign_seats() {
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
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    let lead_run = active_run(&store, project, lead);
    let plan = store
        .get_seat_todo_plan_for_project_lead(lead_run, lead, project, worker)
        .unwrap();
    assert_eq!(plan.seat, worker);
    assert_eq!(plan.items, [] as [hull_core::TodoItem; 0]);
    assert!(matches!(
        store.get_seat_todo_plan_for_project_lead(lead_run, lead, project, foreign_seat),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        store.get_seat_todo_plan_for_project_lead(lead_run, lead, project, SeatId::new()),
        Err(StoreError::SeatNotFound)
    ));
    let worker_run = active_run(&store, project, worker);
    assert_eq!(
        store
            .get_seat_todo_plan_for_project_lead(worker_run, worker, project, lead)
            .unwrap()
            .seat,
        lead
    );
    assert!(matches!(
        store.get_seat_todo_plan_for_project_lead(worker_run, lead, project, worker),
        Err(StoreError::WrongOwner)
    ));
}
