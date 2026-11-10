use super::*;

#[test]
fn wake_delivery_state_survives_store_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(
                CommandId::new(),
                project,
                "Project",
                std::path::Path::new("/project"),
            )
            .unwrap();
        store
            .create_task(CommandId::new(), project, task, "Task", source, owner)
            .unwrap();
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                QueueItemId::new(),
                owner,
                SeatId::new(),
                owner,
            )
            .unwrap();
        let wake = store.pending_wakes(project).unwrap()[0].id;
        store.mark_wake_delivered(project, wake).unwrap();
    }
    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened.pending_wakes(project).unwrap(),
        [] as [hull_store::WakeIntent; 0]
    );
}

#[test]
fn failed_handoff_preserves_source_and_does_not_send_wake() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    let occupied = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Source", source, owner)
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            TaskId::new(),
            "Existing task",
            occupied,
            SeatId::new(),
        )
        .unwrap();
    let before = store.snapshot(project).unwrap();
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            occupied,
            owner,
            SeatId::new(),
            owner
        ),
        Err(StoreError::Sqlite(_))
    ));
    let after = store.snapshot(project).unwrap();
    assert_eq!(after.cursor, before.cursor);
    let source_task = after.tasks.iter().find(|view| view.id == task).unwrap();
    assert_eq!(source_task.queue_items.len(), 1);
    assert_eq!(source_task.queue_items[0].state, "pending");
    assert_eq!(
        store.pending_wakes(project).unwrap(),
        [] as [hull_store::WakeIntent; 0]
    );
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            owner,
        )
        .unwrap();
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}
