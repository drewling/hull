use super::*;

#[test]
fn closing_queue_item_completes_work_without_waking_another_seat() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let item = QueueItemId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    store
        .create_task(CommandId::new(), project, task, "Finish task", item, owner)
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
        )
        .unwrap();

    let snapshot = store.snapshot(project).unwrap();
    let queue_item = &snapshot.tasks[0].queue_items[0];
    assert_eq!(queue_item.state, "completed");
    assert!(queue_item.successor.is_none());
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
}
