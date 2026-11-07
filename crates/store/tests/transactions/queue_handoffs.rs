use super::*;

#[test]
fn handoff_events_are_appended_in_transaction_order() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let source_owner = SeatId::new();
    let target_owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    super::ensure_test_seat(&store, project, source_owner).unwrap();
    super::ensure_test_seat(&store, project, target_owner).unwrap();
    let create_receipt = store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Continue work",
            source,
            source_owner,
        )
        .unwrap();
    assert_eq!(store.project_for_queue_item(source).unwrap(), project);
    let initial_cursor = create_receipt.last_cursor.unwrap();
    let lease = acquire_owner(
        &store,
        project,
        source_owner,
        "test-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let command_id = CommandId::new();

    let receipt = store
        .handoff(
            command_id,
            task,
            source,
            successor,
            source_owner,
            target_owner,
            lease.fence,
        )
        .unwrap();

    assert_eq!(
        receipt.first_cursor.unwrap().get(),
        initial_cursor.get() + 1
    );
    assert_eq!(receipt.last_cursor.unwrap().get(), initial_cursor.get() + 3);
    let page = store.events_after(project, initial_cursor, 10).unwrap();
    assert_eq!(page.events.len(), 3);
    assert!(
        matches!(page.events[0].event, hull_core::DomainEvent::QueueItemClosed { reason: hull_core::QueueItemCloseReason::HandedOff, successor: Some(id), .. } if id == successor)
    );
    assert!(
        matches!(page.events[1].event, hull_core::DomainEvent::QueueItemHandedOff { source: id, successor: next, from_owner, to_owner, .. } if id == source && next == successor && from_owner == source_owner && to_owner == target_owner)
    );
    assert!(
        matches!(page.events[2].event, hull_core::DomainEvent::QueueItemCreated { item: id, owner, predecessor: Some(prev), .. } if id == successor && owner == target_owner && prev == source)
    );
}

#[test]
fn invalid_handoff_edges_fail_without_mutating_source_or_wake_outbox() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let unrelated_task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            unrelated_task,
            "Unrelated task",
            QueueItemId::new(),
            SeatId::new(),
        )
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "test-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );

    let cursor_before_invalid_handoffs = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            source,
            owner,
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::SelfHandoff)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            owner,
            lease.fence
        ),
        Err(StoreError::SameOwnerHandoff)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            unrelated_task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::TaskNotFound)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            SeatId::new(),
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::WrongOwner)
    ));

    let snapshot = store.snapshot(project).unwrap();
    assert_eq!(snapshot.cursor, cursor_before_invalid_handoffs);
    assert_eq!(snapshot.tasks[0].queue_items.len(), 1);
    assert_eq!(snapshot.tasks[0].queue_items[0].state, "pending");
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
}

#[test]
fn stale_owner_generation_cannot_handoff_and_replacement_gets_new_generation() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    let old_lease = acquire_owner(
        &store,
        project,
        owner,
        "old-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::milliseconds(500)),
    );
    std::thread::sleep(Duration::from_millis(550));
    let new_lease = acquire_owner(
        &store,
        project,
        owner,
        "new-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    assert!(new_lease.fence.generation.get() > old_lease.fence.generation.get());

    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            old_lease.fence
        ),
        Err(StoreError::StaleFence)
    ));
    assert_eq!(
        store.snapshot(project).unwrap().tasks[0].queue_items[0].state,
        "pending"
    );
}

#[test]
fn wake_delivery_state_survives_store_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    let wake_id;
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "Project")
            .unwrap();
        store
            .create_task(CommandId::new(), project, task, "Task", source, owner)
            .unwrap();
        let lease = acquire_owner(
            &store,
            project,
            owner,
            "holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        );
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                successor,
                owner,
                SeatId::new(),
                lease.fence,
            )
            .unwrap();
        wake_id = store.pending_wakes(project).unwrap()[0].id;
        super::test_mark_wake_delivered(&store, wake_id, project).unwrap();
        assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    }
    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.pending_wakes(project).unwrap(), Vec::new());
}

#[test]
fn command_replay_uses_command_id_and_payload_not_current_source_state() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let command_id = CommandId::new();
    let successor = QueueItemId::new();
    let target = SeatId::new();
    let receipt = store
        .handoff(
            command_id,
            task,
            source,
            successor,
            owner,
            target,
            lease.fence,
        )
        .unwrap();

    assert_eq!(
        store
            .handoff(
                command_id,
                task,
                source,
                successor,
                owner,
                target,
                lease.fence
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.handoff(
            command_id,
            task,
            source,
            QueueItemId::new(),
            owner,
            target,
            lease.fence
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}

#[test]
fn failed_handoff_rolls_back_source_successor_events_receipt_and_wake() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let first_task = TaskId::new();
    let second_task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    let occupied_successor_id = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            first_task,
            "Source",
            source,
            owner,
        )
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            second_task,
            "Existing task",
            occupied_successor_id,
            SeatId::new(),
        )
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let before = store.snapshot(project).unwrap();
    let before_cursor = before.cursor;
    let failed_command = CommandId::new();

    // The source update occurs before the colliding successor INSERT. SQLite must roll it back.
    assert!(matches!(
        store.handoff(
            failed_command,
            first_task,
            source,
            occupied_successor_id,
            owner,
            SeatId::new(),
            lease.fence,
        ),
        Err(StoreError::Sqlite(_))
    ));

    let after = store.snapshot(project).unwrap();
    assert_eq!(after.cursor, before_cursor);
    let first_task_snapshot = after
        .tasks
        .iter()
        .find(|view| view.id == first_task)
        .unwrap();
    let second_task_snapshot = after
        .tasks
        .iter()
        .find(|view| view.id == second_task)
        .unwrap();
    assert_eq!(first_task_snapshot.queue_items.len(), 1);
    assert_eq!(first_task_snapshot.queue_items[0].state, "pending");
    assert_eq!(second_task_snapshot.queue_items.len(), 1);
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    // A rolled-back command leaves no receipt, so the same ID can be retried with a corrected payload.
    let repaired_successor = QueueItemId::new();
    let receipt = store
        .handoff(
            failed_command,
            first_task,
            source,
            repaired_successor,
            owner,
            SeatId::new(),
            lease.fence,
        )
        .unwrap();
    assert_eq!(receipt.queue_item, Some(repaired_successor));
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    assert!(matches!(
        store.handoff(
            failed_command,
            first_task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            lease.fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));

    assert_terminal_queue_item_cannot_be_handed_off(&store, project, owner, lease.fence);
}

fn assert_terminal_queue_item_cannot_be_handed_off(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
) {
    let task = TaskId::new();
    let source = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Terminal source",
            source,
            owner,
        )
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            source,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .unwrap();
    let terminal_cursor = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            fence,
        ),
        Err(StoreError::QueueItemNotActive)
    ));
    assert_eq!(store.snapshot(project).unwrap().cursor, terminal_cursor);
}
