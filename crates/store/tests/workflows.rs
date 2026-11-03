use hull_core::{
    Actor, ArtifactRef, AttemptId, CommandId, ContentHash, EventCursor, MissionId, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemCloseReason, QueueItemId, RunContext, RunId, Scope,
    SeatId, SliceId, SourceRevision, TaskId, Timestamp, WorkHandoffContext,
};
use hull_store::{
    CreateMissionInput, CreateSliceInput, CreateWorkInput, GeneratePayloadHashV1, RecoveryStart,
    Store, StoreError,
};
use tempfile::TempDir;

fn database(directory: &TempDir) -> std::path::PathBuf {
    directory.path().join("hull.sqlite3")
}

fn artifact(name: &str, bytes: &[u8]) -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new(name).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".to_owned()),
    }
}

fn create_project_and_owner(store: &Store) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Workflow project")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    (project, owner)
}

fn begin_recovery(store: &Store, project: ProjectId) -> hull_store::RecoveryLease {
    match store.begin_project_recovery(project).unwrap() {
        RecoveryStart::Lease(lease) => lease,
        RecoveryStart::AlreadyReady => panic!("dropped operations must close project admission"),
    }
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Implement a feature".to_owned(),
            outcome: "Feature is usable".to_owned(),
            done_condition: "Public behavior is verified".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    (task, item)
}

fn create_mission_and_slice(store: &Store, project: ProjectId) -> (MissionId, SliceId) {
    let mission = MissionId::new();
    store
        .create_mission(CreateMissionInput {
            command_id: CommandId::new(),
            project,
            mission,
            name: "Mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let slice = SliceId::new();
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice,
            name: "Slice".to_owned(),
        })
        .unwrap();
    (mission, slice)
}

fn assert_contextual_handoff_event(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    source: QueueItemId,
    successor: QueueItemId,
    context: &WorkHandoffContext,
) {
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(events.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::QueueItemHandedOff {
            task: event_task,
            source: event_source,
            successor: event_successor,
            context: Some(event_context),
            ..
        } if *event_task == task
            && *event_source == source
            && *event_successor == successor
            && event_context == context
    )));
}

fn create_scoped_work(
    store: &Store,
    project: ProjectId,
    mission: MissionId,
    slice: SliceId,
    owner: SeatId,
) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, Some(mission), Some(slice)).unwrap(),
            title: "Scoped task".to_owned(),
            outcome: "Outcome".to_owned(),
            done_condition: "Done".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    (task, item)
}

fn owner_fence(store: &Store, project: ProjectId, owner: SeatId) -> OwnerFence {
    super::test_acquire_owner(
        store,
        project,
        owner,
        "workflow-owner",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence
}

#[test]
fn project_mission_slice_work_and_snapshot_replay_after_reopen() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let project = ProjectId::new();
    let owner = SeatId::new();
    let mission = MissionId::new();
    let slice = SliceId::new();
    let task = TaskId::new();
    let item = QueueItemId::new();
    let work_command = CommandId::new();
    let create_work = CreateWorkInput {
        command_id: work_command,
        task,
        scope: Scope::new(project, Some(mission), Some(slice)).unwrap(),
        title: "Scoped task".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done condition".to_owned(),
        first_obligation: item,
        owner,
        source_revision: None,
    };

    let store = Store::open(&path).unwrap();
    store
        .create_project(CommandId::new(), project, "Project")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    store
        .create_mission(CreateMissionInput {
            command_id: CommandId::new(),
            project,
            mission,
            name: "Mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice,
            name: "Slice".to_owned(),
        })
        .unwrap();
    let receipt = store.create_work(create_work.clone()).unwrap();
    assert_eq!(receipt.task, Some(task));
    assert_eq!(receipt.queue_item, Some(item));
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.scope.mission(), Some(mission));
    assert_eq!(snapshot.scope.slice(), Some(slice));
    assert_eq!(snapshot.revision, 1);
    assert_eq!(snapshot.obligations.len(), 1);
    assert_eq!(snapshot.obligations[0].id, item);
    assert_eq!(snapshot.obligations[0].queue_version, 1);
    assert_eq!(snapshot.cursor, receipt.last_cursor.unwrap());
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.create_work(create_work).unwrap(), receipt);
    assert_eq!(reopened.work_snapshot(project, task, 10).unwrap(), snapshot);
    assert!(matches!(
        reopened.work_snapshot(project, task, 0),
        Err(StoreError::LimitExceeded)
    ));
    let events = reopened
        .events_after(project, EventCursor::ZERO, 50)
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::WorkIntentRecorded { task: event_task, .. } if event_task == task
    )));
}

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

#[test]
fn failed_duplicate_work_insert_rolls_back_task_and_events() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (existing_task, existing_item) = create_work(&store, project, owner);
    let before = store.events_after(project, EventCursor::ZERO, 50).unwrap();
    let task = TaskId::new();
    let result = store.create_work(CreateWorkInput {
        command_id: CommandId::new(),
        task,
        scope: Scope::new(project, None, None).unwrap(),
        title: "Must roll back".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done".to_owned(),
        first_obligation: existing_item,
        owner,
        source_revision: None,
    });
    assert!(result.is_err());
    assert!(store.work_snapshot(project, task, 10).is_err());
    assert_eq!(
        store
            .work_snapshot(project, existing_task, 10)
            .unwrap()
            .obligations
            .len(),
        1
    );
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 50).unwrap(),
        before
    );
}

#[test]
fn mission_slice_parentage_is_enforced_and_creation_replays() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let mission = MissionId::new();
    let create_mission = CreateMissionInput {
        command_id: CommandId::new(),
        project,
        mission,
        name: "Mission".to_owned(),
        goal: None,
        done_condition: None,
    };
    let mission_receipt = store.create_mission(create_mission.clone()).unwrap();
    assert_eq!(
        store.create_mission(create_mission).unwrap(),
        mission_receipt
    );

    let slice = SliceId::new();
    let create_slice = CreateSliceInput {
        command_id: CommandId::new(),
        parent: Scope::new(project, Some(mission), None).unwrap(),
        slice,
        name: "Slice".to_owned(),
    };
    let slice_receipt = store.create_slice(create_slice.clone()).unwrap();
    assert_eq!(store.create_slice(create_slice).unwrap(), slice_receipt);

    let other_mission = MissionId::new();
    store
        .create_mission(CreateMissionInput {
            command_id: CommandId::new(),
            project,
            mission: other_mission,
            name: "Other mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let before = store.events_after(project, EventCursor::ZERO, 50).unwrap();
    let task = TaskId::new();
    let mismatched_ancestry = store.create_work(CreateWorkInput {
        command_id: CommandId::new(),
        task,
        scope: Scope::new(project, Some(other_mission), Some(slice)).unwrap(),
        title: "Invalid ancestry".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done".to_owned(),
        first_obligation: QueueItemId::new(),
        owner,
        source_revision: None,
    });
    assert!(mismatched_ancestry.is_err());
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 50).unwrap(),
        before
    );
    assert!(store.work_snapshot(project, task, 10).is_err());
}

#[test]
fn foreign_scope_and_owner_rejections_leave_no_work_events() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let other_project = ProjectId::new();
    store
        .create_project(CommandId::new(), other_project, "Other")
        .unwrap();
    let before = store
        .events_after(project, EventCursor::ZERO, 50)
        .unwrap()
        .events
        .len();
    let task = TaskId::new();
    let item = QueueItemId::new();
    let result = store.create_work(CreateWorkInput {
        command_id: CommandId::new(),
        task,
        scope: Scope::new(other_project, None, None).unwrap(),
        title: "Foreign".to_owned(),
        outcome: "Outcome".to_owned(),
        done_condition: "Done".to_owned(),
        first_obligation: item,
        owner,
        source_revision: None,
    });
    assert!(result.is_err());
    assert_eq!(
        store
            .events_after(project, EventCursor::ZERO, 50)
            .unwrap()
            .events
            .len(),
        before
    );
    assert!(store.work_snapshot(project, task, 10).is_err());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One workflow test covers blocker CAS, run admission, and no-op replay against the same durable state."
)]
fn blocker_cas_gates_run_admission_and_noop_replay_keeps_queue_version() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let blocked = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Awaiting input".to_owned()),
        )
        .unwrap();
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.obligations[0].queue_version, 2);
    assert_eq!(
        snapshot.obligations[0].blocked_reason.as_deref(),
        Some("Awaiting input")
    );

    let cursor = snapshot.cursor;
    let noop = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            2,
            fence,
            Some("Awaiting input".to_owned()),
        )
        .unwrap();
    assert_ne!(blocked.command_id, noop.command_id);
    let after_noop = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(after_noop.cursor, cursor);
    assert_eq!(after_noop.obligations[0].queue_version, 2);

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
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            item,
            QueueItemId::new(),
            owner,
            next_owner,
            fence,
        ),
        Err(StoreError::WorkBlocked)
    ));
    assert!(matches!(
        store.close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        ),
        Err(StoreError::WorkBlocked)
    ));

    let run = RunId::new();
    let operation = store.begin_project_operation(project).unwrap();
    let run_context = hull_core::RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        fence,
        vec![],
    );
    assert!(matches!(
        store.begin_run(CommandId::new(), run_context, &operation.as_ref()),
        Err(StoreError::WorkBlocked)
    ));

    let admission_events = store.events_after(project, EventCursor::ZERO, 50).unwrap();
    let generated = store.admit_generate(
        CommandId::new(),
        &GeneratePayloadHashV1(ContentHash::sha256(b"blocked Generate")),
        run,
        AttemptId::new(),
        task,
        &Scope::new(project, None, None).unwrap(),
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"source"),
        )],
        owner,
        "blocked-admission-workflow",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
        &operation.as_ref(),
    );
    assert!(matches!(generated, Err(StoreError::WorkBlocked)));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 50).unwrap(),
        admission_events
    );
    assert!(matches!(
        store.transcript_page(project, run, None, 1, 1024),
        Err(StoreError::RunNotFound)
    ));

    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    let unblocked = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(unblocked.obligations[0].queue_version, 3);
    assert_eq!(unblocked.obligations[0].blocked_reason, None);

    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"source"),
    );
    store
        .begin_run(
            CommandId::new(),
            hull_core::RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            3,
            fence,
            Some("Pause before provider attempt".to_owned()),
        )
        .unwrap();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            route,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WorkBlocked)
    ));
    store
        .set_obligation_blocked(CommandId::new(), task, item, 4, fence, None)
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: SourceRevision::new(
                    ProjectRelativePath::new("instructions.md").unwrap(),
                    ContentHash::sha256(b"source"),
                ),
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "fixture-tool",
            ContentHash::sha256(b"arguments"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            5,
            fence,
            Some("Pause before effect dispatch".to_owned()),
        )
        .unwrap();
    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, fence, &operation.as_ref()),
        Err(StoreError::WorkBlocked)
    ));
    assert_eq!(
        store.recovery_snapshot(project).unwrap().effects[0].state,
        hull_store::EffectState::Intent
    );
}

#[test]
fn blocked_handoff_successor_cannot_claim_its_wake() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let target = SeatId::new();
    store
        .create_seat(CommandId::new(), project, target, "Target", "worker")
        .unwrap();
    let (task, source) = create_work(&store, project, owner);
    let source_fence = owner_fence(&store, project, owner);
    let successor = QueueItemId::new();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            owner,
            target,
            source_fence,
        )
        .unwrap();
    let wake = store
        .pending_wakes(project)
        .unwrap()
        .into_iter()
        .find(|wake| wake.task == task && wake.target == target)
        .unwrap();
    let target_fence = owner_fence(&store, project, target);
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            successor,
            1,
            target_fence,
            Some("Wait for review".to_owned()),
        )
        .unwrap();
    let before_claim = store.events_after(project, EventCursor::ZERO, 50).unwrap();
    let result = super::test_claim_wake(
        &store,
        CommandId::new(),
        project,
        wake.id,
        "blocked-wake-test",
        Timestamp::now(),
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    );
    assert!(matches!(result, Err(StoreError::WorkBlocked)));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 50).unwrap(),
        before_claim
    );
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}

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
fn blocked_work_keeps_prepared_file_write_pending_until_unblocked() {
    let database_dir = TempDir::new().unwrap();
    let project_root = TempDir::new().unwrap();
    let store = Store::open(database(&database_dir)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let fence = owner_fence(&store, project, owner);
    let run = RunId::new();
    let operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            hull_core::RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let write_command = CommandId::new();
    let relative = ProjectRelativePath::new("nested/result.txt").unwrap();
    store
        .prepare_staged_write(
            write_command,
            project_root.path(),
            project,
            run,
            relative.clone(),
            None,
            b"result",
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let target = project_root.path().join("nested/result.txt");
    assert!(!target.exists());

    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Wait before write".to_owned()),
        )
        .unwrap();
    assert!(matches!(
        store.install_staged_write(
            project_root.path(),
            write_command,
            fence,
            &operation.as_ref()
        ),
        Err(StoreError::WorkBlocked)
    ));
    assert!(!target.exists());
    assert!(!project_root.path().join("nested").exists());

    assert!(matches!(
        store.prepare_staged_write(
            CommandId::new(),
            project_root.path(),
            project,
            run,
            ProjectRelativePath::new("nested/blocked.txt").unwrap(),
            None,
            b"blocked",
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WorkBlocked)
    ));

    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    let installed = store
        .install_staged_write(
            project_root.path(),
            write_command,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(installed.status, hull_core::FileWriteStatus::Installed);
    assert_eq!(std::fs::read(target).unwrap(), b"result");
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

#[test]
fn startup_reconcile_skips_blocked_write_and_installs_other_pending_write() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let fence = owner_fence(&store, project, owner);
    let (blocked_task, blocked_item) = create_work(&store, project, owner);
    let (normal_task, _) = create_work(&store, project, owner);
    let source = SourceRevision::new(
        ProjectRelativePath::new("source.txt").unwrap(),
        ContentHash::sha256(b"source"),
    );

    let blocked_run = RunId::new();
    let blocked_operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                blocked_run,
                blocked_task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source.clone()],
            ),
            &blocked_operation.as_ref(),
        )
        .unwrap();
    let blocked_command = CommandId::new();
    store
        .prepare_staged_write(
            blocked_command,
            &root,
            project,
            blocked_run,
            ProjectRelativePath::new("blocked.txt").unwrap(),
            None,
            b"blocked result",
            fence,
            &blocked_operation.as_ref(),
        )
        .unwrap();

    let normal_run = RunId::new();
    let normal_operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                normal_run,
                normal_task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source],
            ),
            &normal_operation.as_ref(),
        )
        .unwrap();
    let normal_command = CommandId::new();
    store
        .prepare_staged_write(
            normal_command,
            &root,
            project,
            normal_run,
            ProjectRelativePath::new("normal.txt").unwrap(),
            None,
            b"normal result",
            fence,
            &normal_operation.as_ref(),
        )
        .unwrap();
    store
        .set_obligation_blocked(
            CommandId::new(),
            blocked_task,
            blocked_item,
            1,
            fence,
            Some("wait for review".to_owned()),
        )
        .unwrap();

    drop(blocked_operation);
    drop(normal_operation);
    let recovery = begin_recovery(&store, project);
    let recovery_ref = recovery.as_ref();
    let reconciled = store
        .reconcile_staged_writes_for_project(&root, project, 10, &recovery_ref)
        .unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0].command_id, normal_command);
    assert_eq!(reconciled[0].status, hull_core::FileWriteStatus::Installed);
    assert_eq!(
        std::fs::read(root.join("normal.txt")).unwrap(),
        b"normal result"
    );
    assert!(!root.join("blocked.txt").exists());
    let startup = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(startup.staged_writes.len(), 1);
    assert_eq!(startup.staged_writes[0].command_id, blocked_command);
}
