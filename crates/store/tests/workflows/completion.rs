use super::*;

#[test]
fn completed_work_can_be_user_accepted_after_reopen_and_replayed() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let evidence = artifact("evidence/result.txt", b"verified result");
    store
        .complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            vec![evidence.clone()],
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let denied_command = CommandId::new();
    let before_denied_acceptance = reopened
        .events_after(project, EventCursor::ZERO, 50)
        .unwrap();
    assert!(
        reopened
            .accept_work(
                denied_command,
                task,
                Actor::Seat(owner),
                2,
                vec![evidence.clone()]
            )
            .is_err()
    );
    assert_eq!(
        reopened
            .events_after(project, EventCursor::ZERO, 50)
            .unwrap(),
        before_denied_acceptance
    );
    assert!(
        reopened
            .work_snapshot(project, task, 10)
            .unwrap()
            .acceptance
            .is_none()
    );

    let accept_command = CommandId::new();
    let accepted = reopened
        .accept_work(accept_command, task, Actor::User, 2, vec![evidence.clone()])
        .unwrap();
    assert_eq!(
        reopened
            .accept_work(accept_command, task, Actor::User, 2, vec![evidence.clone()])
            .unwrap(),
        accepted
    );
    assert!(
        reopened
            .accept_work(
                accept_command,
                task,
                Actor::Seat(owner),
                2,
                vec![evidence.clone()]
            )
            .is_err()
    );
    let snapshot = reopened.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.acceptance.unwrap().actor, Actor::User);
}

#[test]
fn attach_work_evidence_receipt_preflight_is_read_only_and_payload_bound() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let command_id = CommandId::new();
    let evidence_ref = artifact("evidence/attach.txt", b"verified attachment");

    assert_eq!(
        store
            .attach_work_evidence_receipt(command_id, task, item, 1, fence, &evidence_ref)
            .unwrap(),
        None
    );
    assert_eq!(store.work_snapshot(project, task, 10).unwrap().revision, 1);

    let receipt = store
        .attach_work_evidence(command_id, task, item, 1, fence, evidence_ref.clone())
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened
            .attach_work_evidence_receipt(command_id, task, item, 1, fence, &evidence_ref)
            .unwrap(),
        Some(receipt)
    );
    let before_conflict = reopened.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        reopened.attach_work_evidence_receipt(
            command_id,
            task,
            item,
            1,
            fence,
            &artifact("evidence/changed.txt", b"different attachment"),
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        reopened.work_completion_receipt(
            command_id,
            task,
            item,
            1,
            fence,
            std::slice::from_ref(&evidence_ref),
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    let changed_fence = OwnerFence::new(owner, fence.generation.next().unwrap());
    assert!(matches!(
        reopened.attach_work_evidence_receipt(
            command_id,
            task,
            item,
            1,
            changed_fence,
            &evidence_ref,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        reopened.work_snapshot(project, task, 10).unwrap(),
        before_conflict
    );
}

#[test]
fn work_completion_receipt_preflight_is_read_only_and_payload_bound() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let command_id = CommandId::new();
    let evidence = vec![artifact("evidence/complete.txt", b"verified completion")];

    assert_eq!(
        store
            .work_completion_receipt(command_id, task, item, 1, fence, &evidence)
            .unwrap(),
        None
    );
    assert_eq!(store.work_snapshot(project, task, 10).unwrap().revision, 1);

    let receipt = store
        .complete_work_with_evidence(command_id, task, item, 1, fence, evidence.clone())
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened
            .work_completion_receipt(command_id, task, item, 1, fence, &evidence)
            .unwrap(),
        Some(receipt)
    );
    let before_conflict = reopened.work_snapshot(project, task, 10).unwrap();
    let changed_evidence = vec![artifact("evidence/changed.txt", b"different completion")];
    assert!(matches!(
        reopened.work_completion_receipt(command_id, task, item, 1, fence, &changed_evidence),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        reopened.attach_work_evidence_receipt(command_id, task, item, 1, fence, &evidence[0]),
        Err(StoreError::CommandPayloadConflict)
    ));
    let changed_fence = OwnerFence::new(owner, fence.generation.next().unwrap());
    assert!(matches!(
        reopened.work_completion_receipt(command_id, task, item, 1, changed_fence, &evidence),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        reopened.work_snapshot(project, task, 10).unwrap(),
        before_conflict
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One workflow test proves foreign-seat rejection is mutation-free and scope versions stay stable."
)]
fn handoff_rejects_foreign_seat_without_mutation_and_preserves_scope_versions() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let next_owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, next_owner, "Next", "worker")
        .unwrap();
    let other_project = ProjectId::new();
    store
        .create_project(CommandId::new(), other_project, "Other project")
        .unwrap();
    let foreign_owner = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            other_project,
            foreign_owner,
            "Foreign",
            "worker",
        )
        .unwrap();
    let (mission, slice) = create_mission_and_slice(&store, project);
    let (task, item) = create_scoped_work(&store, project, mission, slice, owner);
    let fence = owner_fence(&store, project, owner);
    let command = CommandId::new();
    let successor = QueueItemId::new();

    let before_snapshot = store.work_snapshot(project, task, 10).unwrap();
    let before_events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let foreign_handoff =
        store.handoff(command, task, item, successor, owner, foreign_owner, fence);
    assert!(matches!(foreign_handoff, Err(StoreError::SeatNotFound)));
    assert_eq!(
        store.work_snapshot(project, task, 10).unwrap(),
        before_snapshot
    );
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before_events
    );
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("blocked".to_owned()),
        )
        .unwrap();
    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    store
        .handoff(command, task, item, successor, owner, next_owner, fence)
        .unwrap();

    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    let source_events: Vec<_> = events
        .iter()
        .filter(|event| event.aggregate == hull_core::AggregateId::QueueItem(item))
        .collect();
    assert!(source_events.len() >= 5);
    assert!(
        source_events
            .windows(2)
            .all(|pair| pair[0].aggregate_version < pair[1].aggregate_version)
    );
    assert!(
        source_events
            .iter()
            .all(
                |event| event.scope.project_scope().unwrap().mission() == Some(mission)
                    && event.scope.project_scope().unwrap().slice() == Some(slice)
            )
    );
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}

#[test]
fn close_after_blocker_preserves_scope_and_allocates_next_aggregate_version() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (mission, slice) = create_mission_and_slice(&store, project);
    let (task, item) = create_scoped_work(&store, project, mission, slice, owner);
    let fence = owner_fence(&store, project, owner);
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("blocked".to_owned()),
        )
        .unwrap();
    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();

    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .unwrap();
    let events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    let source_events: Vec<_> = events
        .iter()
        .filter(|event| event.aggregate == hull_core::AggregateId::QueueItem(item))
        .collect();
    assert!(source_events.len() >= 4);
    assert!(
        source_events
            .windows(2)
            .all(|pair| pair[0].aggregate_version < pair[1].aggregate_version)
    );
    assert!(
        source_events
            .iter()
            .all(
                |event| event.scope.project_scope().unwrap().mission() == Some(mission)
                    && event.scope.project_scope().unwrap().slice() == Some(slice)
            )
    );
}

#[test]
fn empty_evidence_cannot_complete_or_accept_work() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);

    assert!(matches!(
        store.complete_work_with_evidence(CommandId::new(), task, item, 1, fence, Vec::new()),
        Err(StoreError::WorkEvidenceMismatch)
    ));
    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .unwrap();
    assert!(matches!(
        store.accept_work(CommandId::new(), task, Actor::User, 1, Vec::new()),
        Err(StoreError::WorkEvidenceMismatch)
    ));
    assert!(
        store
            .work_snapshot(project, task, 10)
            .unwrap()
            .acceptance
            .is_none()
    );
}
