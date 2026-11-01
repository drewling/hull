use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState,
    AwayIntervalId, AwayPolicy, AwayPolicyRevision, BlockedWorkContext, BriefingKind,
    BriefingPageInput, CommandId, ContentHash, DecisionAnswer, DecisionHopState, DecisionId,
    DecisionOption, DecisionOptionId, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionResponsePayload, DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency,
    DecisionValue, EffectId, EventCursor, Generation, OwnerFence, PresenceMode, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SetPresenceInput,
    SourceRevision, TaskId, Timestamp, ToolCallId,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, BlockInterruptedRunInput,
    BlockedRunResumeEligibility, BlockedRunResumeUnavailableReason, CreateDecisionInput,
    CreateWorkInput, GeneratePayloadHashV1, ProjectOperationPermit, RecoveryStart,
    ResumeBlockedGenerateInput, Store, StoreError,
};
use tempfile::TempDir;

fn create_project(store: &Store, name: &str) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, name)
        .expect("public Store project creation succeeds");
    project
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Work during owner absence".to_owned(),
            outcome: "Durable event appears in briefing".to_owned(),
            done_condition: "Completion and evidence are committed".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    (task, item)
}

fn create_seat(store: &Store, project: ProjectId, seat: SeatId) {
    store
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Away-period worker",
            "worker",
        )
        .expect("public Store seat creation succeeds");
}

fn acquire_fence(store: &Store, project: ProjectId, owner: SeatId) -> OwnerFence {
    super::test_acquire_owner(
        store,
        project,
        owner,
        "away-period-owner",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence
}

fn complete_work(
    store: &Store,
    task: TaskId,
    item: QueueItemId,
    fence: OwnerFence,
    label: &str,
) -> (hull_store::CommitReceipt, ArtifactRef) {
    let bytes = format!("verified evidence: {label}");
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new(format!("evidence/{label}.txt")).unwrap(),
        content_hash: ContentHash::sha256(bytes.as_bytes()),
        media_type: Some("text/plain".to_owned()),
    };
    let receipt = store
        .complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            vec![evidence.clone()],
        )
        .unwrap();
    (receipt, evidence)
}

fn start_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (
    TaskId,
    QueueItemId,
    RunId,
    AttemptId,
    OwnerFence,
    ProjectOperationPermit,
) {
    start_run_with_certainty(store, project, owner, false)
}

fn start_tracked_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (
    TaskId,
    QueueItemId,
    RunId,
    AttemptId,
    OwnerFence,
    ProjectOperationPermit,
) {
    start_run_with_certainty(store, project, owner, true)
}

fn start_run_with_certainty(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    dispatch_tracked: bool,
) -> (
    TaskId,
    QueueItemId,
    RunId,
    AttemptId,
    OwnerFence,
    ProjectOperationPermit,
) {
    create_seat(store, project, owner);
    let (task, source_item) = create_work(store, project, owner);
    let fence = acquire_fence(store, project, owner);
    let run = RunId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"pinned instructions"),
    );
    let operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let attempt = AttemptId::new();
    let route = AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "local-store-test".to_owned(),
        model: "no-provider-called".to_owned(),
        source_revision: source,
        credential_ref: None,
    };
    if dispatch_tracked {
        store
            .start_attempt_with_dispatch_tracking(
                CommandId::new(),
                run,
                attempt,
                route,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    } else {
        store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                route,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    }
    (task, source_item, run, attempt, fence, operation)
}

fn route_snapshot() -> AttemptRouteSnapshot {
    AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "local-store-test".to_owned(),
        model: "no-provider-called".to_owned(),
        source_revision: SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    }
}

fn recover_attempt(
    store: &Store,
    project: ProjectId,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    recovery: &hull_store::RecoveryRef,
) -> Result<hull_store::CommitReceipt, StoreError> {
    store.transition_attempt_during_recovery(
        CommandId::new(),
        project,
        run,
        attempt,
        AttemptState::Interrupted,
        fence,
        recovery,
    )
}

fn recover_run(
    store: &Store,
    project: ProjectId,
    run: RunId,
    fence: OwnerFence,
    recovery: &hull_store::RecoveryRef,
) -> Result<hull_store::CommitReceipt, StoreError> {
    store.transition_run_during_recovery(
        CommandId::new(),
        project,
        run,
        RunState::Interrupted,
        fence,
        recovery,
    )
}

fn handoff_work(
    store: &Store,
    task: TaskId,
    source: QueueItemId,
    successor: QueueItemId,
    sender: SeatId,
    recipient: SeatId,
    fence: OwnerFence,
) {
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            sender,
            recipient,
            fence,
        )
        .unwrap();
}

fn assert_returned_handoff_chain(
    snapshot: &hull_store::WorkSnapshot,
    successor: QueueItemId,
    returned_successor: QueueItemId,
    original_owner: SeatId,
    first_recipient: SeatId,
) {
    assert_eq!(snapshot.obligations.len(), 3);
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::HandedOff
    );
    assert_eq!(snapshot.obligations[1].id, successor);
    assert_eq!(snapshot.obligations[1].owner, first_recipient);
    assert_eq!(
        snapshot.obligations[1].state,
        hull_store::QueueItemState::HandedOff
    );
    assert_eq!(snapshot.obligations[2].id, returned_successor);
    assert_eq!(snapshot.obligations[2].owner, original_owner);
    assert_eq!(
        snapshot.obligations[2].state,
        hull_store::QueueItemState::Pending
    );
}

fn assert_one_pending_wake_for(store: &Store, project: ProjectId, task: TaskId, target: SeatId) {
    assert_eq!(
        store
            .pending_wakes(project)
            .unwrap()
            .iter()
            .filter(|wake| wake.task == task && wake.target == target)
            .count(),
        1
    );
}

fn acquire_replacement_recovery_fence(
    store: &Store,
    database: &std::path::Path,
    project: ProjectId,
    owner: SeatId,
    foreign_owner: SeatId,
    run_attempt: (RunId, AttemptId),
    original_fence: OwnerFence,
) -> (hull_store::RecoveryLease, OwnerFence) {
    let (run, attempt) = run_attempt;
    let recovery = match store.begin_project_recovery(project).unwrap() {
        RecoveryStart::Lease(recovery) => recovery,
        RecoveryStart::AlreadyReady => panic!("active run must require recovery"),
    };
    rusqlite::Connection::open(database)
        .unwrap()
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            rusqlite::params![
                (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                owner.to_string()
            ],
        )
        .unwrap();
    let replacement = store
        .acquire_owner_during_recovery(
            project,
            owner,
            "away-period-recovery-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &recovery.as_ref(),
        )
        .unwrap()
        .fence;
    assert_ne!(replacement.generation, original_fence.generation);
    assert!(matches!(
        recover_attempt(
            store,
            project,
            run,
            attempt,
            original_fence,
            &recovery.as_ref()
        ),
        Err(StoreError::StaleFence)
    ));
    assert!(matches!(
        recover_run(store, project, run, original_fence, &recovery.as_ref()),
        Err(StoreError::StaleFence)
    ));

    let foreign_fence = store
        .acquire_owner_during_recovery(
            project,
            foreign_owner,
            "foreign-recovery-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &recovery.as_ref(),
        )
        .unwrap()
        .fence;
    assert!(matches!(
        recover_attempt(
            store,
            project,
            run,
            attempt,
            foreign_fence,
            &recovery.as_ref()
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        recover_run(store, project, run, foreign_fence, &recovery.as_ref()),
        Err(StoreError::WrongOwner)
    ));
    store
        .release_owner_during_recovery(
            project,
            foreign_fence,
            "foreign-recovery-owner",
            &recovery.as_ref(),
        )
        .unwrap();
    (recovery, replacement)
}

#[test]
fn handed_off_run_requires_original_attempt_to_finish_even_after_work_returns() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("terminal-handoff.sqlite3")).unwrap();
    let project = create_project(&store, "Terminal handoff project");
    let owner = SeatId::new();
    let target = SeatId::new();
    create_seat(&store, project, target);
    let (task, source, run, attempt, fence, operation) = start_run(&store, project, owner);
    let successor = QueueItemId::new();

    handoff_work(&store, task, source, successor, owner, target, fence);

    let target_fence = acquire_fence(&store, project, target);
    let returned_successor = QueueItemId::new();
    handoff_work(
        &store,
        task,
        successor,
        returned_successor,
        target,
        owner,
        target_fence,
    );
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            target_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));

    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            route_snapshot(),
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            ToolCallId::new(),
            "handoff-follow-up",
            ContentHash::sha256(b"arguments"),
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_returned_handoff_chain(&snapshot, successor, returned_successor, owner, target);
    assert_one_pending_wake_for(&store, project, task, target);
}

#[test]
fn admitted_sender_can_cancel_after_handoff_without_cancelling_successor() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("cancel-handoff.sqlite3")).unwrap();
    let project = create_project(&store, "Cancel handoff project");
    let owner = SeatId::new();
    let target = SeatId::new();
    create_seat(&store, project, target);
    let (task, source, run, attempt, fence, operation) = start_run(&store, project, owner);
    let successor = QueueItemId::new();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            owner,
            target,
            fence,
        )
        .unwrap();

    let target_fence = acquire_fence(&store, project, target);
    assert!(matches!(
        store.cancel_run_attempt(
            CommandId::new(),
            run,
            attempt,
            target_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));

    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence, &operation.as_ref())
        .unwrap();

    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.obligations.len(), 2);
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::HandedOff
    );
    assert_eq!(snapshot.obligations[1].id, successor);
    assert_eq!(
        snapshot.obligations[1].state,
        hull_store::QueueItemState::Pending
    );
    assert_eq!(snapshot.obligations[1].owner, target);
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned { run: event_run, state: RunState::Cancelled }
            if event_run == run
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::AttemptTransitioned { run: event_run, attempt: event_attempt, state: AttemptState::Cancelled }
            if event_run == run && event_attempt == attempt
    )));
}

#[test]
fn legacy_run_without_handoff_keeps_ordinary_owner_terminalization() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("legacy-run.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Legacy run project");
    let owner = SeatId::new();
    let (_task, _source, run, attempt, fence, operation) = start_run(&store, project, owner);
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE runs SET source_queue_item_id=NULL WHERE id=?1",
            [run.to_string()],
        )
        .unwrap();

    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
}

#[test]
fn legacy_run_without_source_pin_stays_fail_closed_but_recovery_can_interrupt_it() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("legacy-handoff.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Legacy handoff project");
    let owner = SeatId::new();
    let target = SeatId::new();
    create_seat(&store, project, target);
    let (task, source, run, attempt, fence, operation) = start_run(&store, project, owner);
    let successor = QueueItemId::new();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            owner,
            target,
            fence,
        )
        .unwrap();
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE runs SET source_queue_item_id=NULL WHERE id=?1",
            [run.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    drop(operation);
    let (recovery, recovery_fence) = acquire_replacement_recovery_fence(
        &store,
        &database,
        project,
        owner,
        target,
        (run, attempt),
        fence,
    );
    recover_attempt(
        &store,
        project,
        run,
        attempt,
        recovery_fence,
        &recovery.as_ref(),
    )
    .unwrap();
    recover_run(&store, project, run, recovery_fence, &recovery.as_ref()).unwrap();
    recovery.finish(&store).unwrap();

    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.obligations[1].id, successor);
    assert_eq!(
        snapshot.obligations[1].state,
        hull_store::QueueItemState::Pending
    );
    assert_eq!(snapshot.obligations[1].owner, target);
}

fn seed_decision(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    obligation: QueueItemId,
    requester: SeatId,
    fence: OwnerFence,
    answer: bool,
) -> (DecisionId, DecisionOptionId, EventCursor) {
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let now = Timestamp::now();
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: hull_core::DecisionOrigin {
            task: Some(task),
            obligation: Some(obligation),
            requester,
            requester_generation: fence.generation,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Choose the accepted option".to_owned(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Continue with recorded evidence".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    let routed = store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            fence: Some(fence),
            user_override_reason: None,
        })
        .unwrap();
    if !answer {
        return (decision, option, routed.last_cursor.unwrap());
    }
    let cursor = answer_decision(store, decision, option);
    (decision, option, cursor)
}

fn answer_decision(store: &Store, decision: DecisionId, option: DecisionOptionId) -> EventCursor {
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("accepted".to_owned()),
                },
                proposal: None,
                model_proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: None,
        })
        .unwrap()
        .last_cursor
        .unwrap()
}

fn briefing(
    store: &Store,
    interval: AwayIntervalId,
    projects: Vec<ProjectId>,
    cursor: Option<hull_core::BriefingCursor>,
    limit: usize,
) -> Result<hull_core::BriefingPage, StoreError> {
    store.briefing_page(BriefingPageInput {
        interval,
        actor: Actor::User,
        authorized_projects: projects,
        cursor,
        limit,
    })
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public Store scenario checks presence revisioning, exact replay, and durability across reopen."
)]
fn public_store_presence_is_replay_safe_revisioned_and_durable() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("away.sqlite3");
    let store = Store::open(&database).unwrap();
    let initial = store.away_policy().unwrap();
    assert_eq!(initial, AwayPolicy::default());
    let interval = AwayIntervalId::new();
    let start = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::FIRST,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };

    let started = store.set_presence(start).unwrap();
    let start_cursor = started.first_cursor.unwrap();
    assert_eq!(started.first_cursor, started.last_cursor);
    assert_eq!(store.set_presence(start).unwrap(), started);
    assert_eq!(store.away_policy().unwrap().revision.get(), 2);
    assert_eq!(store.away_policy().unwrap().active_interval, Some(interval));
    assert_eq!(
        store.away_interval(interval).unwrap().unwrap().start_cursor,
        start_cursor
    );

    let away_noop = store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    assert_eq!(away_noop.first_cursor, None);
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::PresenceNotAuthorized)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::RevisionConflict)
    ));

    let close = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::new(2).unwrap(),
        mode: PresenceMode::Present,
        interval: Some(interval),
    };
    let returned = store.set_presence(close).unwrap();
    let end_cursor = returned.first_cursor.unwrap();
    assert_eq!(returned.first_cursor, returned.last_cursor);
    assert_eq!(store.set_presence(close).unwrap(), returned);
    assert_eq!(store.away_policy().unwrap().mode, PresenceMode::Present);
    assert_eq!(store.away_policy().unwrap().revision.get(), 3);
    assert_eq!(
        store
            .away_interval(interval)
            .unwrap()
            .unwrap()
            .ended
            .unwrap()
            .end_cursor,
        end_cursor
    );
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
    let saved = reopened.away_interval(interval).unwrap().unwrap();
    assert_eq!(saved.start_cursor, start_cursor);
    assert_eq!(saved.ended.unwrap().end_cursor, end_cursor);
    assert_eq!(reopened.set_presence(start).unwrap(), started);
    assert_eq!(reopened.set_presence(close).unwrap(), returned);
}

fn interrupt_briefing_run(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    operation: &ProjectOperationPermit,
) {
    let operation = operation.as_ref();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Interrupted,
            fence,
            &operation,
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            fence,
            &operation,
        )
        .unwrap();
}

fn block_safe_briefing_run(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    operation: &ProjectOperationPermit,
) {
    let operation = operation.as_ref();
    let (records, snapshot) = store.context_transcripts_with_snapshot(run).unwrap();
    store
        .block_interrupted_run(
            &BlockInterruptedRunInput {
                command_id: CommandId::new(),
                run,
                attempt,
                fence,
                transcript_records: records.clone(),
                transcript_snapshot: snapshot.clone(),
            },
            &operation,
        )
        .unwrap();
    assert_eq!(
        store
            .blocked_run_resume_status(run)
            .unwrap()
            .unwrap()
            .eligibility,
        BlockedRunResumeEligibility::Safe
    );
    store
        .admit_blocked_generate(
            &ResumeBlockedGenerateInput {
                command_id: CommandId::new(),
                external_payload_hash: GeneratePayloadHashV1(ContentHash::sha256(
                    b"safe briefing continuation",
                )),
                run,
                attempt: AttemptId::new(),
                route: route_snapshot(),
                fence,
                transcript_records: records,
                transcript_snapshot: snapshot,
            },
            &operation,
        )
        .unwrap();
    assert!(store.blocked_run_resume_status(run).unwrap().is_none());
}

fn prepare_uncertain_briefing_retry(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    operation: &ProjectOperationPermit,
) -> AttemptId {
    interrupt_briefing_run(store, run, attempt, fence, operation);
    let operation = operation.as_ref();
    let retry_attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"tracked retry payload"));
    store
        .admit_interrupted_generate_with_dispatch_tracking(
            CommandId::new(),
            &payload,
            run,
            retry_attempt,
            &route_snapshot(),
            fence,
            &operation,
        )
        .unwrap();
    store
        .mark_provider_dispatch_possible(CommandId::new(), run, retry_attempt, fence, &operation)
        .unwrap();
    retry_attempt
}

fn block_uncertain_briefing_run(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    operation: &ProjectOperationPermit,
) {
    let operation = operation.as_ref();
    let (records, snapshot) = store.context_transcripts_with_snapshot(run).unwrap();
    store
        .block_interrupted_run(
            &BlockInterruptedRunInput {
                command_id: CommandId::new(),
                run,
                attempt,
                fence,
                transcript_records: records.clone(),
                transcript_snapshot: snapshot.clone(),
            },
            &operation,
        )
        .unwrap();
    let eligibility = store
        .blocked_run_resume_status(run)
        .unwrap()
        .unwrap()
        .eligibility;
    assert!(matches!(
        eligibility,
        BlockedRunResumeEligibility::Unavailable { ref reasons }
            if reasons.contains(&BlockedRunResumeUnavailableReason::ProviderMayHaveDispatched)
    ));
    assert!(matches!(
        store.admit_blocked_generate(
            &ResumeBlockedGenerateInput {
                command_id: CommandId::new(),
                external_payload_hash: GeneratePayloadHashV1(ContentHash::sha256(
                    b"unsafe briefing continuation",
                )),
                run,
                attempt: AttemptId::new(),
                route: route_snapshot(),
                fence,
                transcript_records: records,
                transcript_snapshot: snapshot,
            },
            &operation,
        ),
        Err(StoreError::InvalidTransition)
    ));
}

fn assert_briefing_history_pages(
    store: &Store,
    project: ProjectId,
    interval: AwayIntervalId,
    expected: &[(BriefingKind, RunId)],
) {
    let mut cursor = None;
    for (index, (kind, run)) in expected.iter().enumerate() {
        let page = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor,
                limit: 1,
            })
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(&page.items[0].kind, kind);
        assert_eq!(page.items[0].run.as_ref(), Some(run));

        cursor = page.next;
        if index + 1 < expected.len() {
            assert!(cursor.is_some());
        } else {
            assert!(cursor.is_none());
        }
    }
}

#[test]
fn public_store_briefing_pages_blocked_history_and_legacy_interruption_conservatively() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("blocked-briefing.sqlite3")).unwrap();
    let project = create_project(&store, "Blocked briefing history");

    let safe_owner = SeatId::new();
    let (_, _, safe_run, safe_attempt, safe_fence, safe_operation) =
        start_tracked_run(&store, project, safe_owner);
    let unsafe_owner = SeatId::new();
    let (_, _, unsafe_run, unsafe_attempt, unsafe_fence, unsafe_operation) =
        start_run(&store, project, unsafe_owner);
    let legacy_owner = SeatId::new();
    let (_, _, legacy_run, legacy_attempt, legacy_fence, legacy_operation) =
        start_run(&store, project, legacy_owner);

    let interval = AwayIntervalId::new();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();

    block_safe_briefing_run(&store, safe_run, safe_attempt, safe_fence, &safe_operation);

    let tracked_retry_attempt = prepare_uncertain_briefing_retry(
        &store,
        unsafe_run,
        unsafe_attempt,
        unsafe_fence,
        &unsafe_operation,
    );
    block_uncertain_briefing_run(
        &store,
        unsafe_run,
        tracked_retry_attempt,
        unsafe_fence,
        &unsafe_operation,
    );

    interrupt_briefing_run(
        &store,
        legacy_run,
        legacy_attempt,
        legacy_fence,
        &legacy_operation,
    );

    assert!(
        store
            .blocked_run_resume_status(legacy_run)
            .unwrap()
            .is_none()
    );

    assert_briefing_history_pages(
        &store,
        project,
        interval,
        &[
            (BriefingKind::Blocked, safe_run),
            (BriefingKind::Uncertain, unsafe_run),
            (BriefingKind::Blocked, unsafe_run),
            (BriefingKind::Uncertain, legacy_run),
        ],
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public briefing scenario compares completed, failed, uncertain, and waiting persisted work facts."
)]
fn public_store_briefing_projects_completed_failed_uncertain_and_waiting_facts() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("briefing.sqlite3");
    let store = Store::open(&database).unwrap();
    let authorized = create_project(&store, "Authorized project");
    let authorized_second = create_project(&store, "Second authorized project");
    let excluded = create_project(&store, "Unapproved project");
    let owner = SeatId::new();
    let interval = AwayIntervalId::new();
    let started = store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();

    create_seat(&store, authorized, owner);
    let (work_task, work_item) = create_work(&store, authorized, owner);
    let work_fence = acquire_fence(&store, authorized, owner);
    let (work_receipt, evidence) = complete_work(&store, work_task, work_item, work_fence, "done");

    let (failed_task, _failed_source, failed_run, failed_attempt, failed_fence, failed_operation) =
        start_run(&store, authorized, SeatId::new());
    store
        .transition_attempt(
            CommandId::new(),
            failed_run,
            failed_attempt,
            AttemptState::Failed,
            failed_fence,
            &failed_operation.as_ref(),
        )
        .unwrap();
    let failed_receipt = store
        .transition_run(
            CommandId::new(),
            failed_run,
            RunState::Failed,
            failed_fence,
            &failed_operation.as_ref(),
        )
        .unwrap();
    let (
        _interrupted_task,
        _interrupted_source,
        interrupted_run,
        interrupted_attempt,
        interrupted_fence,
        interrupted_operation,
    ) = start_run(&store, authorized, SeatId::new());
    store
        .transition_attempt(
            CommandId::new(),
            interrupted_run,
            interrupted_attempt,
            AttemptState::Interrupted,
            interrupted_fence,
            &interrupted_operation.as_ref(),
        )
        .unwrap();
    let interrupted_receipt = store
        .transition_run(
            CommandId::new(),
            interrupted_run,
            RunState::Interrupted,
            interrupted_fence,
            &interrupted_operation.as_ref(),
        )
        .unwrap();

    let waiting_owner = SeatId::new();
    create_seat(&store, authorized, waiting_owner);
    let (waiting_task, waiting_item) = create_work(&store, authorized, waiting_owner);
    let waiting_fence = acquire_fence(&store, authorized, waiting_owner);
    let blocked = store
        .set_obligation_blocked(
            CommandId::new(),
            waiting_task,
            waiting_item,
            1,
            waiting_fence,
            Some("Awaiting human confirmation".to_owned()),
        )
        .unwrap();

    let answered_owner = SeatId::new();
    create_seat(&store, authorized, answered_owner);
    let (answered_task, answered_item) = create_work(&store, authorized, answered_owner);
    let answered_fence = acquire_fence(&store, authorized, answered_owner);
    let (answered_decision, _answered_option, answered_cursor) = seed_decision(
        &store,
        authorized,
        answered_task,
        answered_item,
        answered_owner,
        answered_fence,
        true,
    );
    let answered_event = store
        .events_after(authorized, EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .find(|event| {
            matches!(
                &event.event,
                hull_core::DomainEvent::DecisionAnswered { snapshot, .. }
                    if snapshot.request.id == answered_decision
            )
        })
        .expect("public event history contains the answered decision event");

    let open_owner = SeatId::new();
    create_seat(&store, authorized, open_owner);
    let (open_task, open_item) = create_work(&store, authorized, open_owner);
    let open_fence = acquire_fence(&store, authorized, open_owner);
    let (open_decision, open_option, waiting_decision_cursor) = seed_decision(
        &store, authorized, open_task, open_item, open_owner, open_fence, false,
    );

    let second_owner = SeatId::new();
    create_seat(&store, authorized_second, second_owner);
    let (second_task, second_item) = create_work(&store, authorized_second, second_owner);
    let second_fence = acquire_fence(&store, authorized_second, second_owner);
    complete_work(
        &store,
        second_task,
        second_item,
        second_fence,
        "second-authorized",
    );

    let excluded_owner = SeatId::new();
    create_seat(&store, excluded, excluded_owner);
    let (excluded_task, excluded_item) = create_work(&store, excluded, excluded_owner);
    let excluded_fence = acquire_fence(&store, excluded, excluded_owner);
    let (excluded_receipt, _) = complete_work(
        &store,
        excluded_task,
        excluded_item,
        excluded_fence,
        "excluded",
    );

    let page = briefing(
        &store,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert_eq!(page.high_water, excluded_receipt.last_cursor.unwrap());
    let find = |kind| page.items.iter().find(|item| item.kind == kind).unwrap();
    let completed = find(BriefingKind::WorkCompleted);
    assert_eq!(completed.project, authorized);
    assert_eq!(completed.task, Some(work_task));
    assert_eq!(completed.cursor, work_receipt.last_cursor.unwrap());
    assert_eq!(completed.evidence, vec![evidence]);
    assert!(page.items.iter().any(|item| {
        item.kind == BriefingKind::WorkCompleted
            && item.project == authorized_second
            && item.task == Some(second_task)
    }));
    let failed = find(BriefingKind::Failure);
    assert_eq!(failed.project, authorized);
    assert_eq!(failed.task, Some(failed_task));
    assert_eq!(failed.run, Some(failed_run));
    assert_eq!(failed.cursor, failed_receipt.last_cursor.unwrap());
    let uncertain = find(BriefingKind::Uncertain);
    assert_eq!(uncertain.run, Some(interrupted_run));
    assert_eq!(uncertain.cursor, interrupted_receipt.last_cursor.unwrap());
    let answered = page
        .items
        .iter()
        .find(|item| item.kind == BriefingKind::DecisionAnswered)
        .expect("answered decision projects as an answered fact");
    assert_eq!(answered.project, authorized);
    assert_eq!(answered.decision, Some(answered_decision));
    assert_eq!(answered.event, answered_event.id);
    assert_eq!(answered.cursor, answered_cursor);
    let waiting = find(BriefingKind::Waiting);
    assert_eq!(waiting.task, Some(waiting_task));
    assert_eq!(waiting.cursor, blocked.last_cursor.unwrap());
    let waiting_decision = page
        .items
        .iter()
        .find(|item| item.kind == BriefingKind::Waiting && item.decision == Some(open_decision))
        .expect("unanswered decision remains a waiting fact");
    assert_eq!(waiting_decision.cursor, waiting_decision_cursor);
    assert!(page.items.iter().all(|item| item.project != excluded));
    assert!(
        page.items
            .iter()
            .all(|item| item.cursor > started.last_cursor.unwrap())
    );

    let events_before_reads = store
        .events_after(authorized, EventCursor::ZERO, 100)
        .unwrap();
    let repeat = briefing(
        &store,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert_eq!(repeat, page);
    assert_eq!(
        store
            .events_after(authorized, EventCursor::ZERO, 100)
            .unwrap(),
        events_before_reads,
        "briefing reads must not append project events"
    );
    drop(failed_operation);
    drop(interrupted_operation);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let reopened_page = briefing(
        &reopened,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert_eq!(reopened_page, page);
    assert!(matches!(
        briefing(
            &reopened,
            interval,
            vec![authorized, authorized_second],
            None,
            0
        ),
        Err(StoreError::LimitExceeded)
    ));
    let unblocked = reopened
        .set_obligation_blocked(
            CommandId::new(),
            waiting_task,
            waiting_item,
            2,
            waiting_fence,
            None,
        )
        .unwrap();
    assert!(unblocked.last_cursor.unwrap() > blocked.last_cursor.unwrap());
    let after_unblock = briefing(
        &reopened,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert!(
        after_unblock
            .items
            .iter()
            .all(|item| !(item.kind == BriefingKind::Waiting && item.task == Some(waiting_task)))
    );
    let open_decision_answer_cursor = answer_decision(&reopened, open_decision, open_option);
    let after_decision_answer = briefing(
        &reopened,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert!(after_decision_answer.items.iter().any(|item| {
        item.kind == BriefingKind::DecisionAnswered
            && item.decision == Some(open_decision)
            && item.cursor == open_decision_answer_cursor
    }));
    assert!(after_decision_answer.items.iter().all(|item| {
        !(item.kind == BriefingKind::Waiting && item.decision == Some(open_decision))
    }));

    let returned = reopened
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .unwrap();
    let closed_page = briefing(
        &reopened,
        interval,
        vec![authorized, authorized_second],
        None,
        20,
    )
    .unwrap();
    assert_eq!(closed_page.high_water, returned.last_cursor.unwrap());
    assert!(closed_page.items.iter().all(|item| {
        item.cursor > started.last_cursor.unwrap() && item.cursor < returned.first_cursor.unwrap()
    }));
    assert!(
        closed_page.items.iter().all(|item| {
            !(item.kind == BriefingKind::Waiting && item.task == Some(waiting_task))
        })
    );
}

#[test]
fn public_store_briefing_cursor_pins_open_interval_high_water_across_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("briefing-cursor.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Cursor project");
    let owner = SeatId::new();
    create_seat(&store, project, owner);
    let interval = AwayIntervalId::new();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();

    let (first_task, first_item) = create_work(&store, project, owner);
    let fence = acquire_fence(&store, project, owner);
    complete_work(&store, first_task, first_item, fence, "first");
    let (second_task, second_item) = create_work(&store, project, owner);
    complete_work(&store, second_task, second_item, fence, "second");
    let first_page = briefing(&store, interval, vec![project], None, 1).unwrap();
    assert_eq!(first_page.items.len(), 1);
    let continuation = first_page
        .next
        .clone()
        .expect("second item has a next page");
    let pinned_high_water = first_page.high_water;

    let (later_task, later_item) = create_work(&store, project, owner);
    complete_work(&store, later_task, later_item, fence, "later");
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let second_page = briefing(
        &reopened,
        interval,
        vec![project],
        Some(continuation.clone()),
        1,
    )
    .unwrap();
    assert_eq!(second_page.high_water, pinned_high_water);
    assert_eq!(second_page.items.len(), 1);
    assert_ne!(second_page.items[0].task, Some(later_task));
    assert_eq!(
        briefing(&reopened, interval, vec![project], Some(continuation), 1).unwrap(),
        second_page,
        "replaying an opaque page cursor is stable"
    );
    let fresh = briefing(&reopened, interval, vec![project], None, 10).unwrap();
    assert!(fresh.items.iter().any(|item| item.task == Some(later_task)));

    let tampered = hull_core::BriefingCursor::from_encoded("not-a-valid-cursor".to_owned());
    assert!(matches!(
        briefing(&reopened, interval, vec![project], Some(tampered), 1),
        Err(error) if error.is_kind(&StoreError::InvalidBriefingCursor)
    ));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One durable workflow test protects the atomic outcome, terminalization, replay, and acceptance linkage across reopen."
)]
fn declared_work_outcome_closes_final_assignment_and_survives_acceptance_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("work-outcome.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("evidence/result.txt").unwrap(),
        content_hash: ContentHash::sha256(b"recorded result"),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .attach_work_evidence(CommandId::new(), task, item, 1, fence, artifact.clone())
        .unwrap();

    let declaration = CommandId::new();
    let completion_effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            completion_effect,
            ToolCallId::new(),
            "project.complete_work",
            ContentHash::sha256(b"completion arguments"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .mark_effect_dispatched(
            CommandId::new(),
            completion_effect,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    let receipt = store
        .declare_work_completed_with_permit(
            declaration,
            task,
            item,
            run,
            attempt,
            2,
            fence,
            "Implemented and verified the result".to_owned(),
            vec![artifact.clone()],
            &operation.as_ref(),
        )
        .unwrap();
    assert_eq!(
        store
            .declare_work_completed_with_permit(
                declaration,
                task,
                item,
                run,
                attempt,
                2,
                fence,
                "Implemented and verified the result".to_owned(),
                vec![artifact.clone()],
                &operation.as_ref(),
            )
            .unwrap(),
        receipt,
        "exact command replay returns its original receipt after closing the item"
    );
    assert!(matches!(
        store.declare_work_completed_with_permit(
            declaration,
            task,
            item,
            run,
            attempt,
            2,
            fence,
            "different result".to_owned(),
            vec![artifact.clone()],
            &operation.as_ref(),
        ),
        Err(StoreError::CommandPayloadConflict)
    ));

    let declared = store.work_snapshot(project, task, 10).unwrap();
    let outcome = declared.completion.as_ref().unwrap();
    assert_eq!(outcome.revision, 3);
    assert_eq!(outcome.result, "Implemented and verified the result");
    assert_eq!(outcome.actor, Actor::Seat(owner));
    assert_eq!(outcome.source_item, item);
    assert_eq!(outcome.source_run, run);
    assert_eq!(outcome.source_attempt, attempt);
    assert_eq!(outcome.evidence, vec![artifact.clone()]);
    assert!(outcome.current);
    assert!(!outcome.accepted);
    assert_eq!(
        declared.obligations[0].state,
        hull_store::QueueItemState::Completed
    );

    assert!(matches!(
        store.transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            route_snapshot(),
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            ToolCallId::new(),
            "after-work-completion",
            ContentHash::sha256(b"arguments"),
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            run,
            AttemptId::new(),
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::AttemptNotFound)
    ));
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            RunId::new(),
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        ),
        Err(StoreError::RunNotFound)
    ));
    let stale_fence = OwnerFence::new(owner, Generation::new(fence.generation.get() + 1).unwrap());
    assert!(matches!(
        store.transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            stale_fence,
            &operation.as_ref(),
        ),
        Err(StoreError::StaleFence)
    ));
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    for terminal_state in [RunState::Completed, RunState::Cancelled, RunState::Failed] {
        let error = store
            .transition_run(
                CommandId::new(),
                run,
                terminal_state,
                fence,
                &operation.as_ref(),
            )
            .expect_err("unsettled completion effect must prevent run terminalization");
        assert!(matches!(error, StoreError::InvalidTransition), "{error:?}");
    }
    store
        .settle_effect(
            CommandId::new(),
            completion_effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            fence,
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    store
        .accept_work(CommandId::new(), task, Actor::User, 3, vec![artifact])
        .unwrap();
    drop(operation);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let accepted = reopened.work_snapshot(project, task, 10).unwrap();
    let outcome = accepted.completion.as_ref().unwrap();
    assert_eq!(
        accepted.acceptance.as_ref().unwrap().outcome_revision,
        Some(3)
    );
    assert!(outcome.current);
    assert!(outcome.accepted);
    let recently_done = reopened.project_recently_done(project).unwrap();
    let projected = recently_done
        .items
        .iter()
        .find(|item| item.task == task)
        .expect("accepted work remains in Recently done");
    let completion = projected
        .completion
        .as_ref()
        .expect("the exact accepted completion is projected");
    assert_eq!(completion.revision, 3);
    assert_eq!(completion.result, "Implemented and verified the result");
    assert_eq!(completion.actor, Actor::Seat(owner));
    assert!(completion.current);

    let replay = |caller, result| {
        reopened.replay_work_outcome(hull_store::WorkOutcomeReplayInput {
            command_id: declaration,
            scope: &accepted.scope,
            task,
            run,
            attempt,
            fence: caller,
            result,
            evidence: &outcome.evidence,
        })
    };
    assert_eq!(
        replay(fence, "Implemented and verified the result").unwrap(),
        Some(receipt.clone()),
        "acceptance, terminalization and Store reopen do not change exact replay"
    );
    assert!(matches!(
        replay(fence, "different result"),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        replay(stale_fence, "Implemented and verified the result"),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        replay(
            OwnerFence::new(SeatId::new(), fence.generation),
            "Implemented and verified the result"
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        reopened.replay_work_outcome(hull_store::WorkOutcomeReplayInput {
            command_id: declaration,
            scope: &accepted.scope,
            task,
            run,
            attempt,
            fence,
            result: "Implemented and verified the result",
            evidence: &[],
        }),
        Err(StoreError::CommandPayloadConflict)
    ));

    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE work_acceptances SET outcome_revision=999 WHERE task_id=?1",
            [task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        reopened.project_recently_done(project),
        Err(StoreError::MalformedRecord)
    ));
    assert_eq!(
        replay(fence, "Implemented and verified the result").unwrap(),
        Some(receipt.clone()),
        "replay does not depend on the later mutable acceptance projection"
    );
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE events SET payload=json_set(payload,'$.correlation',?1) WHERE cursor=?2",
            rusqlite::params![
                CommandId::new().to_string(),
                i64::try_from(receipt.first_cursor.unwrap().get()).unwrap()
            ],
        )
        .unwrap();
    assert!(matches!(
        replay(fence, "Implemented and verified the result"),
        Err(StoreError::MalformedRecord)
    ));
}

#[test]
fn work_outcome_rejects_stale_fence_and_unattached_evidence_without_closing_work() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("rejected-work-outcome.sqlite3")).unwrap();
    let project = create_project(&store, "Rejected outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);
    let foreign_owner = SeatId::new();
    create_seat(&store, project, foreign_owner);
    let foreign_fence = acquire_fence(&store, project, foreign_owner);
    let unattached = ArtifactRef {
        path: ProjectRelativePath::new("evidence/not-attached.txt").unwrap(),
        content_hash: ContentHash::sha256(b"not attached"),
        media_type: Some("text/plain".to_owned()),
    };
    let newer_generation = Generation::new(fence.generation.get() + 1).unwrap();
    let stale_fence = OwnerFence::new(owner, newer_generation);
    assert!(matches!(
        store.declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            foreign_fence,
            "Foreign owner must not persist".to_owned(),
            vec![],
            &operation.as_ref(),
        ),
        Err(StoreError::WrongOwner)
    ));
    assert!(matches!(
        store.declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            stale_fence,
            "Should not persist".to_owned(),
            vec![],
            &operation.as_ref(),
        ),
        Err(StoreError::StaleFence)
    ));
    assert!(matches!(
        store.declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            2,
            fence,
            "Stale revision must not persist".to_owned(),
            vec![],
            &operation.as_ref(),
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            fence,
            "Should not persist".to_owned(),
            vec![unattached],
            &operation.as_ref(),
        ),
        Err(StoreError::WorkEvidenceMismatch)
    ));
    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(snapshot.revision, 1);
    assert_eq!(snapshot.completion, None);
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
}

#[path = "work_outcome_cancellation.rs"]
mod work_outcome_cancellation;

#[test]
fn later_pending_work_does_not_revoke_declared_run_terminalization() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("later-work-after-outcome.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Later work project");
    let owner = SeatId::new();
    let (task, item, run, attempt, fence, operation) = start_run(&store, project, owner);

    store
        .declare_work_completed_with_permit(
            CommandId::new(),
            task,
            item,
            run,
            attempt,
            1,
            fence,
            "The declared work result remains durable".to_owned(),
            Vec::new(),
            &operation.as_ref(),
        )
        .unwrap();

    // Model a later legitimate work revision. The current public Store API does not yet expose
    // adding another obligation to an existing task, so seed the resulting rows directly.
    let later_item = QueueItemId::new();
    let connection = rusqlite::Connection::open(&database).unwrap();
    assert_eq!(
        connection
            .execute(
                "UPDATE work_intents SET revision=revision+1 WHERE task_id=?1",
                [task.to_string()],
            )
            .unwrap(),
        1
    );
    connection
        .execute(
            "INSERT INTO queue_items(id,task_id,owner,state,predecessor,successor,version,blocked_reason) VALUES(?1,?2,?3,'pending',NULL,NULL,1,NULL)",
            rusqlite::params![later_item.to_string(), task.to_string(), SeatId::new().to_string()],
        )
        .unwrap();
    drop(connection);

    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    let snapshot = store.work_snapshot(project, task, 10).unwrap();
    assert!(!snapshot.completion.as_ref().unwrap().current);
    assert!(
        snapshot
            .obligations
            .iter()
            .any(|obligation| obligation.id == later_item
                && obligation.state == hull_store::QueueItemState::Pending)
    );
}
