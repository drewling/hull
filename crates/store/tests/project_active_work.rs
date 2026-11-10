use hull_core::{CommandId, ProjectId, QueueItemId, Scope, SeatId, TaskId};
use hull_store::{CreateWorkInput, Store};
use tempfile::TempDir;

#[test]
fn active_work_lists_all_work_for_the_project() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Hull",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_project(
            CommandId::new(),
            other_project,
            "Other",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "implementer")
        .unwrap();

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
            .unwrap();
    }
    let page = store.project_active_work(project).unwrap();
    assert_eq!(page.items.len(), 9);
    assert!(!page.has_more);
    assert!(page.items.iter().all(|item| item.scope
        == hull_core::ViewAvailability::Available(Scope::new(project, None, None).unwrap())));
    assert!(page.items.iter().all(|item| {
        item.pending_obligations
            == hull_core::ViewAvailability::Available(hull_store::PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
    }));
    assert_eq!(
        store
            .project_active_work(other_project)
            .unwrap()
            .items
            .len(),
        0
    );
}
