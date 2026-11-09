use hull_core::{CommandId, ProjectId, QueueItemId, Scope, SeatId, TaskId};
use hull_store::{CreateWorkInput, Store};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

fn create_project_with_seat(store: &Store, name: &str) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, name)
        .expect("project should be created");
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "implementer")
        .expect("seat should be created");
    (project, seat)
}

#[test]
fn active_work_is_project_scoped_complete_and_keeps_scope_and_pending_owners() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (project, seat) = create_project_with_seat(&store, "Hull");
    let (other_project, other_seat) = create_project_with_seat(&store, "Other");
    let ad_hoc_task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            other_project,
            ad_hoc_task,
            "Other project task",
            QueueItemId::new(),
            other_seat,
        )
        .expect("other project task should be created");

    let before_cursor = store
        .project_active_work(project)
        .expect("active work should be readable before creation")
        .work_cursor;
    for index in 0..9 {
        store
            .create_work(CreateWorkInput {
                command_id: CommandId::new(),
                task: TaskId::new(),
                scope: Scope::new(project, None, None).unwrap(),
                title: format!("Active task {index}"),
                outcome: "Complete the requested work".to_owned(),
                done_condition: "The result is verified".to_owned(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            })
            .expect("work should be created");
    }
    let page = store
        .project_active_work(project)
        .expect("active work should be readable");
    assert_eq!(page.project, project);
    assert_eq!(page.items.len(), 9);
    assert!(!page.has_more);
    assert!(page.work_cursor > before_cursor);
    assert!(page.items.iter().all(|item| item.scope
        == hull_core::ViewAvailability::Available(Scope::new(project, None, None).unwrap())));
    assert!(page.items.iter().all(|item| {
        item.pending_obligations
            == hull_core::ViewAvailability::Available(hull_store::PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
    }));

    let other_page = store
        .project_active_work(other_project)
        .expect("other project work should be readable");
    assert_eq!(other_page.items.len(), 1);
    assert!(!other_page.has_more);
    assert_eq!(other_page.items[0].task, ad_hoc_task);
    assert_eq!(
        other_page.items[0].scope,
        hull_core::ViewAvailability::Unavailable
    );
}

#[test]
fn active_work_rejects_missing_projects() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);

    assert!(matches!(
        store.project_active_work(ProjectId::new()),
        Err(hull_store::StoreError::ProjectNotFound)
    ));
}
