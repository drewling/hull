use super::*;

#[test]
fn snapshots_and_event_pages_have_cursor_boundaries() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let snapshot = store.snapshot(project).unwrap();
    assert_eq!(snapshot.cursor.get(), 1);
    let events = store.events_after(project, EventCursor::ZERO, 10).unwrap();
    assert_eq!(events.events.len(), 1);
    assert_eq!(events.next_cursor, snapshot.cursor);
    assert!(matches!(
        store.events_after(project, EventCursor::ZERO, 0),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // One end-to-end close/replay assertion against real SQLite.
fn close_queue_item_commits_terminal_reason_without_successor_or_wake_and_replays() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let item = QueueItemId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let created = store
        .create_task(CommandId::new(), project, task, "Finish task", item, owner)
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let before_close = created.last_cursor.unwrap();
    let command_id = CommandId::new();

    let receipt = store
        .close_queue_item(
            command_id,
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            lease.fence,
        )
        .unwrap();
    assert_eq!(receipt.first_cursor, receipt.last_cursor);
    assert_eq!(receipt.task, Some(task));
    assert_eq!(receipt.queue_item, Some(item));

    let page = store.events_after(project, before_close, 10).unwrap();
    assert_eq!(page.events.len(), 1);
    assert!(matches!(
        page.events[0].event,
        hull_core::DomainEvent::QueueItemClosed {
            task: event_task,
            item: event_item,
            reason: QueueItemCloseReason::Completed,
            successor: None,
        } if event_task == task && event_item == item
    ));
    let snapshot = store.snapshot(project).unwrap();
    let queue_item = &snapshot.tasks[0].queue_items[0];
    assert_eq!(queue_item.state, "completed");
    assert!(queue_item.successor.is_none());
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    // A duplicate command returns its committed receipt before terminal-state validation.
    assert_eq!(
        store
            .close_queue_item(
                command_id,
                task,
                item,
                owner,
                QueueItemCloseReason::Completed,
                lease.fence,
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.close_queue_item(
            command_id,
            task,
            item,
            owner,
            QueueItemCloseReason::Cancelled,
            lease.fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        store
            .events_after(project, before_close, 10)
            .unwrap()
            .events
            .len(),
        1
    );

    let other_task = TaskId::new();
    let other_item = QueueItemId::new();
    let before_other = store
        .create_task(
            CommandId::new(),
            project,
            other_task,
            "Cancel task",
            other_item,
            owner,
        )
        .unwrap()
        .last_cursor
        .unwrap();
    assert!(matches!(
        store.close_queue_item(
            CommandId::new(),
            other_task,
            other_item,
            owner,
            QueueItemCloseReason::HandedOff,
            lease.fence,
        ),
        Err(StoreError::InvalidCloseSuccessor)
    ));
    assert_eq!(
        store
            .snapshot(project)
            .unwrap()
            .tasks
            .iter()
            .find(|view| view.id == other_task)
            .unwrap()
            .queue_items[0]
            .state,
        "pending"
    );
    let cancelled = store
        .close_queue_item(
            CommandId::new(),
            other_task,
            other_item,
            owner,
            QueueItemCloseReason::Cancelled,
            lease.fence,
        )
        .unwrap();
    let cancellation_event = store.events_after(project, before_other, 10).unwrap();
    assert_eq!(cancellation_event.events.len(), 1);
    assert!(matches!(
        cancellation_event.events[0].event,
        hull_core::DomainEvent::QueueItemClosed {
            reason: QueueItemCloseReason::Cancelled,
            successor: None,
            ..
        }
    ));
    assert_eq!(
        cancelled.last_cursor,
        Some(cancellation_event.events[0].cursor)
    );
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
}
