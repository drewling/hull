use super::*;

#[test]
fn handoff_keeps_one_chain_and_writes_successor_wake_atomically() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let next_owner = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            project,
            next_owner,
            "Next owner",
            "worker",
        )
        .unwrap();
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let successor = QueueItemId::new();
    let command = CommandId::new();
    let receipt = store
        .handoff(command, task, item, successor, owner, next_owner, fence)
        .unwrap();
    assert_eq!(receipt.task, Some(task));
    assert_eq!(receipt.queue_item, Some(successor));
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.obligations.len(), 2);
    assert_eq!(snapshot.obligations[0].successor, Some(successor));
    assert_eq!(snapshot.obligations[1].predecessor, Some(item));
    assert_eq!(snapshot.obligations[1].owner, next_owner);
    assert_eq!(
        store
            .pending_wakes(project)
            .unwrap()
            .into_iter()
            .filter(|wake| wake.task == task && wake.target == next_owner)
            .count(),
        1
    );
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened
            .handoff(command, task, item, successor, owner, next_owner, fence)
            .unwrap(),
        receipt
    );
    assert_eq!(reopened.work_snapshot(project, task, 10).unwrap(), snapshot);
    assert_eq!(reopened.pending_wakes(project).unwrap().len(), 1);
}

#[test]
fn contextual_handoff_rejects_unattached_refs_and_persists_exact_context_across_reopen() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let target = SeatId::new();
    store
        .create_seat(CommandId::new(), project, target, "Successor", "worker")
        .unwrap();
    let (task, source) = create_work(&store, project, owner);
    let successor = QueueItemId::new();
    let fence = owner_fence(&store, project, owner);
    let attached = artifact("evidence/result.md", b"result bytes");
    store
        .attach_work_evidence(CommandId::new(), task, source, 1, fence, attached.clone())
        .unwrap();

    let context = WorkHandoffContext {
        summary: "Completed the investigation.\nThe source evidence is attached.".to_owned(),
        next_action: "Review the source and implement the fix.".to_owned(),
        evidence: vec![attached.clone()],
    };
    let command = CommandId::new();
    let invalid = WorkHandoffContext {
        evidence: vec![artifact("evidence/other.md", b"not attached")],
        ..context.clone()
    };
    assert!(matches!(
        store.handoff_with_context(
            command, task, source, successor, owner, target, fence, &invalid,
        ),
        Err(StoreError::InvalidHandoffEvidence)
    ));
    let before = store.work_snapshot(project, task, 20).unwrap();
    assert_eq!(
        before.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
    assert_eq!(before.obligations.len(), 1);
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    let receipt = store
        .handoff_with_context(
            command, task, source, successor, owner, target, fence, &context,
        )
        .unwrap();
    assert_eq!(
        store
            .handoff_with_context(
                command, task, source, successor, owner, target, fence, &context,
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.handoff_with_context(
            command,
            task,
            source,
            successor,
            owner,
            target,
            fence,
            &WorkHandoffContext {
                next_action: "Different action".to_owned(),
                ..context.clone()
            },
        ),
        Err(StoreError::CommandPayloadConflict)
    ));

    drop(store);
    let reopened = Store::open(database(&directory)).unwrap();
    assert_eq!(
        reopened
            .handoff_with_context(
                command, task, source, successor, owner, target, fence, &context,
            )
            .unwrap(),
        receipt
    );
    let snapshot = reopened.work_snapshot(project, task, 20).unwrap();
    let successor_record = snapshot
        .obligations
        .iter()
        .find(|obligation| obligation.id == successor)
        .unwrap();
    let handoff = successor_record.handoff.as_ref().unwrap();
    assert_eq!(handoff.task, task);
    assert_eq!(handoff.source, source);
    assert_eq!(handoff.successor, successor);
    assert_eq!(handoff.from_owner, owner);
    assert_eq!(handoff.to_owner, target);
    assert_eq!(handoff.context, context);
    assert_contextual_handoff_event(&reopened, project, task, source, successor, &context);
}
