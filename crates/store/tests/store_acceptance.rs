use hull_core::{
    CommandId, EventCursor, ProjectId, QueueItemCloseReason, QueueItemId, SeatId, TaskId, Timestamp,
};
use hull_store::{Store, StoreError, WakeState};
use std::time::Duration;
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Acceptance project")
        .expect("project should be created");
    project
}

fn version_at_least(found: &str, expected: (u32, u32, u32)) -> bool {
    let mut parts = found.split('.').filter_map(|part| part.parse::<u32>().ok());
    let found = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    found >= expected
}

#[test]
fn store_uses_supported_linked_sqlite_and_holds_single_coordinator_lock() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);

    assert!(version_at_least(Store::linked_sqlite_version(), (3, 51, 3)));
    store.verify_durability().unwrap();
    assert!(matches!(
        Store::open(directory.path().join("hull.sqlite3")),
        Err(StoreError::CoordinatorAlreadyRunning)
    ));
    assert_eq!(store.database_path(), directory.path().join("hull.sqlite3"));
}

#[test]
#[allow(clippy::too_many_lines)] // One end-to-end transaction/replay assertion against real SQLite.
fn handoff_is_atomic_ordered_and_replayable_after_source_closes() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let first_owner = SeatId::new();
    let second_owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    let create_receipt = store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Continue work",
            source,
            first_owner,
        )
        .unwrap();
    let initial_cursor = create_receipt.last_cursor.unwrap();
    let lease = store
        .acquire_owner(
            first_owner,
            "test-holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    let command_id = CommandId::new();

    let receipt = store
        .handoff(
            command_id,
            task,
            source,
            successor,
            first_owner,
            second_owner,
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
        matches!(page.events[1].event, hull_core::DomainEvent::QueueItemHandedOff { source: id, successor: next, from_owner, to_owner, .. } if id == source && next == successor && from_owner == first_owner && to_owner == second_owner)
    );
    assert!(
        matches!(page.events[2].event, hull_core::DomainEvent::QueueItemCreated { item: id, owner, predecessor: Some(prev), .. } if id == successor && owner == second_owner && prev == source)
    );

    let pending = store.pending_wakes(project).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].target, second_owner);
    assert_eq!(pending[0].state, WakeState::Pending);
    assert_eq!(pending[0].attempts, 0);

    // Receipt lookup occurs before source-state validation, so replay is safe after handoff.
    assert_eq!(
        store
            .handoff(
                command_id,
                task,
                source,
                successor,
                first_owner,
                second_owner,
                lease.fence
            )
            .unwrap(),
        receipt
    );
    assert_eq!(
        store
            .events_after(project, initial_cursor, 10)
            .unwrap()
            .events
            .len(),
        3
    );
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);

    drop(store);
    let reopened = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let replayed = reopened
        .handoff(
            command_id,
            task,
            source,
            successor,
            first_owner,
            second_owner,
            lease.fence,
        )
        .unwrap();
    assert_eq!(replayed, receipt);
    assert_eq!(
        reopened
            .events_after(project, initial_cursor, 10)
            .unwrap()
            .events
            .len(),
        3
    );
    assert_eq!(reopened.pending_wakes(project).unwrap().len(), 1);

    let snapshot = reopened.snapshot(project).unwrap();
    assert_eq!(snapshot.cursor, receipt.last_cursor.unwrap());
    let task_view = snapshot.tasks.iter().find(|view| view.id == task).unwrap();
    assert_eq!(task_view.queue_items.len(), 2);
    assert_eq!(task_view.queue_items[0].successor, Some(successor));
    assert_eq!(task_view.queue_items[1].predecessor, Some(source));
}

#[test]
fn invalid_handoff_edges_fail_without_mutating_source_or_wake_outbox() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    let lease = store
        .acquire_owner(
            owner,
            "test-holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();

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

    let snapshot = store.snapshot(project).unwrap();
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
    let old_lease = store
        .acquire_owner(
            owner,
            "old-holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::milliseconds(1)),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let new_lease = store
        .acquire_owner(
            owner,
            "new-holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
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
        let lease = store
            .acquire_owner(
                owner,
                "holder",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
            )
            .unwrap();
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
        store.mark_wake_delivered(wake_id).unwrap();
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
    let lease = store
        .acquire_owner(
            owner,
            "holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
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
    let lease = store
        .acquire_owner(
            owner,
            "holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    let before = store.snapshot(project).unwrap();
    let before_cursor = before.cursor;

    // The source update occurs before the colliding successor INSERT. SQLite must roll it back.
    assert!(matches!(
        store.handoff(
            CommandId::new(),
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
}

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
    let created = store
        .create_task(CommandId::new(), project, task, "Finish task", item, owner)
        .unwrap();
    let lease = store
        .acquire_owner(
            owner,
            "holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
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
