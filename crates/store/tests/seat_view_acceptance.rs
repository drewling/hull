use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, CacheWriteDetails, CommandId, ContentHash,
    CostAmount, CurrencyCode, DeliveryGuardState, DeliveryPolicy, EventCursor, Generation,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRetirementReason,
    HeldDeliverySource, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId,
    Scope, SeatId, SourceRevision, TaskId, TerminalReason, Timestamp, TokenUsage, TranscriptCursor,
    UsageRecord, UsageRoute, UsageStatus, ViewAvailability,
};
use hull_store::{
    GeneratePayloadHashV1, HeldDeliveryInput, RetireHeldDeliveryInput, SeatMessageAdmission,
    SeatMessageAdmissionInput, Store, StoreError,
};
use tempfile::TempDir;

#[path = "seat_view_acceptance/mission_usage.rs"]
mod mission_usage;
#[path = "usage_pages.rs"]
mod usage_pages;

fn create_roster(store: &Store, project: ProjectId, seats: &[SeatId]) {
    store
        .create_project(CommandId::new(), project, "Roster")
        .unwrap();
    for seat in seats {
        store
            .create_seat(CommandId::new(), project, *seat, "Seat", "builder")
            .unwrap();
    }
}

fn payload() -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new("held/input.json").unwrap(),
        content_hash: ContentHash::sha256(b"held input"),
        media_type: Some("application/json".into()),
    }
}

fn start_usage_attempt(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    fence: OwnerFence,
) -> (RunId, AttemptId, hull_store::ProjectOperationPermit) {
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Usage projection",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"usage projection instructions"),
    );
    let run = RunId::new();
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
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "anthropic".into(),
                route: "usage-test".into(),
                model: "fixture-model".into(),
                source_revision: source,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (run, attempt, operation)
}

#[test]
fn seat_view_snapshot_is_complete_coherent_and_read_only_across_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let first = SeatId::new();
    let second = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[first, second]);
    let before = store.events_after(project, EventCursor::ZERO, 100).unwrap();

    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    assert_eq!(snapshot.availability, ViewAvailability::Available(()));
    assert_eq!(snapshot.seats.len(), 2);
    assert!(snapshot.seats.iter().any(|seat| seat.seat == first));
    assert!(snapshot.seats.iter().any(|seat| seat.seat == second));
    assert_eq!(snapshot.cursor, before.next_cursor);
    assert!(
        snapshot
            .seats
            .iter()
            .all(|seat| matches!(seat.last_activity, hull_core::LastActivity::At(_)))
    );
    for seat in &snapshot.seats {
        assert_eq!(seat.generation, ViewAvailability::Available(None));
        assert_eq!(seat.pod, ViewAvailability::Unsupported);
        assert_eq!(seat.delivery.effective_guard, DeliveryGuardState::Unknown);
        assert_eq!(
            seat.delivery.quiescence,
            hull_core::QuiescenceState::Unknown
        );
        let ViewAvailability::Available(usage) = &seat.usage else {
            panic!("usage projection should be available");
        };
        assert_eq!(usage.status, UsageStatus::Unknown);
        assert_eq!(usage.token_coverage, hull_core::UsageCoverage::Unknown);
    }
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before,
        "a read must not append events or wake work"
    );
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let after_reopen = reopened.seat_view_snapshot(project, 10).unwrap();
    assert_eq!(after_reopen.project, snapshot.project);
    assert_eq!(after_reopen.cursor, snapshot.cursor);
    assert_eq!(after_reopen.seats, snapshot.seats);
    assert!(after_reopen.observed_at >= snapshot.observed_at);
    assert!(matches!(
        reopened.seat_view_snapshot(project, 1),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn durable_pause_blocks_generate_admission_without_partial_run_or_event() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Paused Generate admission",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    let before = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"guarded instructions"),
    );
    let run = RunId::new();
    let operation = store.begin_project_operation(project).unwrap();
    let result = store.admit_generate(
        CommandId::new(),
        &GeneratePayloadHashV1(ContentHash::sha256(b"guarded Generate payload")),
        run,
        AttemptId::new(),
        task,
        &Scope::new(project, None, None).unwrap(),
        vec![source],
        seat,
        "guarded-admission-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
        &operation.as_ref(),
    );
    assert!(matches!(result, Err(StoreError::ControlBlocked)));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before,
        "failed admission neither creates a run event nor advances the cursor"
    );
    assert!(matches!(
        store.transcript_page(project, run, None, 1, 1024),
        Err(StoreError::RunNotFound)
    ));
}

#[test]
fn durable_pause_blocks_direct_begin_run_admission() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("direct-begin-run.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let owner = super::test_acquire_owner(
        &store,
        project,
        seat,
        "direct-begin-run-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap();
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Paused direct run",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            Some(owner.fence.generation),
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    let before = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        owner.fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"direct paused run"),
        )],
    );
    let operation = store.begin_project_operation(project).unwrap();
    assert!(matches!(
        store.begin_run(CommandId::new(), context, &operation.as_ref()),
        Err(StoreError::ControlBlocked)
    ));
    drop(operation);
    let recovery = match store.begin_project_recovery(project).unwrap() {
        hull_store::RecoveryStart::Lease(recovery) => recovery,
        hull_store::RecoveryStart::AlreadyReady => {
            panic!("abandoned run admission must close the gate")
        }
    };
    recovery.finish(&store).unwrap();
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One end-to-end test verifies pause state, atomic receipt, and exact replay through the public Store API."
)]
fn seat_message_pause_is_atomic_and_replay_returns_the_same_held_receipt() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Seat message held admission",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();

    let command = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.json").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let message = SeatMessageAdmissionInput {
        delivery: HeldDeliveryId::new(),
        expected_generation: None,
        expected_control_revision: 1,
        source: HeldDeliverySource {
            actor: Actor::User,
            command,
        },
        payload: payload(),
    };
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(b"user seat message"));
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1));
    let operation = store.begin_project_operation(project).unwrap();
    let admission = store
        .admit_seat_message(
            command,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            vec![route_source.clone()],
            seat,
            "seat-message-test",
            expires_at,
            &message,
            &operation.as_ref(),
        )
        .unwrap();
    let SeatMessageAdmission::Held { record, receipt } = admission else {
        panic!("paused delivery should be held");
    };
    assert_eq!(record.reason, HeldDeliveryReason::DeliveryPaused);
    assert_eq!(record.source.actor, Actor::User);
    assert_eq!(record.source.command, command);
    assert!(matches!(
        store.transcript_page(project, run, None, 1, 1024),
        Err(StoreError::RunNotFound)
    ));

    operation
        .complete_without_generation(&store)
        .expect("held delivery command completes without leaving the project closed");
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            1,
            DeliveryPolicy::Automatic,
        )
        .unwrap();
    let replay_operation = store.begin_project_operation(project).unwrap();
    let replay = store
        .admit_seat_message(
            command,
            &payload_hash,
            run,
            attempt,
            task,
            &scope,
            vec![route_source],
            seat,
            "seat-message-test",
            expires_at,
            &message,
            &replay_operation.as_ref(),
        )
        .unwrap();
    assert_eq!(
        replay,
        SeatMessageAdmission::Held { record, receipt },
        "replay preserves the original held disposition and receipt"
    );
    replay_operation
        .complete_without_generation(&store)
        .expect("held delivery command completes without leaving the project closed");
}

#[test]
fn seat_message_for_busy_seat_is_held_without_creating_another_run() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let lease = super::test_acquire_owner(
        &store,
        project,
        seat,
        "busy-seat-admission-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    )
    .unwrap();
    let fence = lease.fence;
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            Some(fence.generation),
            0,
            DeliveryPolicy::Automatic,
        )
        .unwrap();
    let _attempt = start_usage_attempt(&store, project, seat, fence);

    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Message to a busy seat",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let command = CommandId::new();
    let proposed_run = RunId::new();
    let proposed_attempt = AttemptId::new();
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(b"busy seat message"));
    let message = SeatMessageAdmissionInput {
        delivery: HeldDeliveryId::new(),
        expected_generation: Some(fence.generation),
        expected_control_revision: 1,
        source: HeldDeliverySource {
            actor: Actor::User,
            command,
        },
        payload: payload(),
    };
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.json").unwrap(),
        ContentHash::sha256(b"busy seat route"),
    );
    let operation = store.begin_project_operation(project).unwrap();
    let admission = store
        .admit_seat_message(
            command,
            &payload_hash,
            proposed_run,
            proposed_attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![route_source],
            seat,
            "busy-seat-admission-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &message,
            &operation.as_ref(),
        )
        .unwrap();
    let SeatMessageAdmission::Held { record, .. } = admission else {
        panic!("a busy seat should hold the message instead of starting a run");
    };
    assert_eq!(record.reason, HeldDeliveryReason::SeatBusy);
    operation
        .complete_without_generation(&store)
        .expect("held message operation completes without a run");

    let connection = rusqlite::Connection::open(&database).unwrap();
    let runs: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE project_id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let proposed_run_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
            [proposed_run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(runs, 1, "only the already-running run should exist");
    assert!(
        !proposed_run_exists,
        "held admission must not create its run row"
    );
}

#[test]
fn admitted_seat_message_cannot_complete_as_a_no_generation_operation() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Admitted seat message",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
        .unwrap();

    let command = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let message = SeatMessageAdmissionInput {
        delivery: HeldDeliveryId::new(),
        expected_generation: None,
        expected_control_revision: 1,
        source: HeldDeliverySource {
            actor: Actor::User,
            command,
        },
        payload: payload(),
    };
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.json").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(b"admitted seat message"));
    let operation = store.begin_project_operation(project).unwrap();
    let result = store
        .admit_seat_message(
            command,
            &payload_hash,
            run,
            attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source.clone()],
            seat,
            "seat-message-admission-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &message,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(result, SeatMessageAdmission::Admitted(_)));
    let replay = store
        .admit_seat_message(
            command,
            &payload_hash,
            run,
            attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source],
            seat,
            "seat-message-admission-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &message,
            &operation.as_ref(),
        )
        .unwrap();
    assert!(matches!(replay, SeatMessageAdmission::Admitted(_)));

    assert!(matches!(
        operation.complete_without_generation(&store),
        Err(StoreError::InvalidOperationPermit)
    ));
    let recovery = store.begin_project_recovery(project).unwrap();
    let hull_store::RecoveryStart::Lease(recovery) = recovery else {
        panic!("abandoned admitted operation must require recovery");
    };
    assert!(matches!(
        recovery.finish(&store),
        Err(StoreError::RecoveryBlocked)
    ));
    assert!(matches!(
        store.begin_project_operation(project),
        Err(StoreError::RecoveryRequired)
    ));
}

#[test]
fn held_delivery_pages_keep_the_initial_sequence_boundary() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);

    let make_input = || HeldDeliveryInput {
        id: HeldDeliveryId::new(),
        project,
        seat,
        expected_generation: None,
        source: HeldDeliverySource {
            actor: Actor::User,
            command: CommandId::new(),
        },
        payload: payload(),
        reason: HeldDeliveryReason::ControlStateUnknown,
        expected_control_revision: 0,
    };
    let first = make_input();
    let second = make_input();
    for input in [first.clone(), second.clone()] {
        store.record_held_delivery(CommandId::new(), input).unwrap();
    }

    let page_one = store.held_delivery_page(project, seat, None, 1).unwrap();
    assert_eq!(page_one.records.len(), 1);
    let continuation = page_one
        .next_cursor
        .expect("second record is in the first snapshot");
    let later = make_input();
    store
        .record_held_delivery(CommandId::new(), later.clone())
        .unwrap();

    let page_two = store
        .held_delivery_page(project, seat, Some(continuation), 1)
        .unwrap();
    assert_eq!(page_two.records.len(), 1);
    assert_eq!(page_two.records[0].id, second.id);
    assert!(page_two.next_cursor.is_none());
    assert!(!page_two.records.iter().any(|record| record.id == later.id));
}

#[test]
fn usage_projection_keeps_partial_coverage_currencies_revisions_and_cache_details() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let fence = super::test_acquire_owner(
        &store,
        project,
        seat,
        "usage-projection-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    )
    .unwrap()
    .fence;

    let mut operations = Vec::new();
    for (index, (currency, catalog, bucket)) in [("USD", "catalog-b", 5), ("EUR", "catalog-a", 7)]
        .into_iter()
        .enumerate()
    {
        let (run, attempt, operation) = start_usage_attempt(&store, project, seat, fence);
        let usage = UsageRecord {
            report_key: format!("usage-{index}"),
            run,
            attempt,
            scope: Scope::new(project, None, None).unwrap(),
            seat,
            route: UsageRoute {
                provider: "anthropic".into(),
                model: "fixture-model".into(),
                price_catalog_revision: Some(catalog.into()),
            },
            tokens: Some(TokenUsage {
                input: 10 + index as u64,
                output: 3,
                cache_read: Some(2),
                cache_write: Some(bucket),
                cache_write_details: Some(CacheWriteDetails::Anthropic {
                    cache_write_5m: Some(bucket),
                    cache_write_1h: Some(0),
                }),
            }),
            cost: Some(CostAmount {
                micros: 100 + index as u64,
                currency: CurrencyCode::new(currency).unwrap(),
            }),
            status: UsageStatus::ProviderReported,
            terminal_reason: TerminalReason::Completed,
        };
        store
            .record_usage(CommandId::new(), usage, fence, &operation.as_ref())
            .unwrap();
        operations.push(operation);
    }
    let complete_usage = store
        .seat_view_snapshot(project, 10)
        .unwrap()
        .seats
        .remove(0)
        .usage;
    let ViewAvailability::Available(complete_usage) = complete_usage else {
        panic!("usage projection should be available");
    };
    let complete_tokens = complete_usage
        .tokens
        .expect("complete provider reports should include aggregate tokens");
    assert_eq!(complete_tokens.cache_read, Some(4));
    assert_eq!(complete_tokens.cache_write, Some(12));

    let (_, _, missing_usage_operation) = start_usage_attempt(&store, project, seat, fence);
    operations.push(missing_usage_operation);

    let usage = store
        .seat_view_snapshot(project, 10)
        .unwrap()
        .seats
        .remove(0)
        .usage;
    let ViewAvailability::Available(usage) = usage else {
        panic!("usage projection should be available");
    };
    assert_eq!(usage.status, UsageStatus::ProviderReported);
    assert_eq!(usage.token_coverage, hull_core::UsageCoverage::Partial);
    assert_eq!(usage.cost_coverage, hull_core::UsageCoverage::Partial);
    let tokens = usage
        .tokens
        .expect("known token subtotal should be retained");
    assert_eq!(tokens.input, 21);
    assert_eq!(tokens.output, 6);
    assert_eq!(tokens.cache_read, None);
    assert_eq!(tokens.cache_write, None);
    assert_eq!(tokens.cache_write_details, None);
    assert_eq!(usage.costs.len(), 2);
    assert_eq!(usage.catalog_revisions, vec!["catalog-a", "catalog-b"]);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One pagination scenario verifies a stable high-water cursor while later transcript commits arrive."
)]
fn transcript_pages_freeze_high_water_and_reject_cross_project_cursors() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    create_roster(&store, other_project, &[SeatId::new()]);

    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Transcript pages",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let fence = super::test_acquire_owner(
        &store,
        project,
        seat,
        "transcript-page-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    )
    .unwrap()
    .fence;
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"transcript instructions"),
    );
    let run = RunId::new();
    let operation = store.begin_project_operation(project).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source],
            ),
            &operation.as_ref(),
        )
        .unwrap();

    let artifact = |sequence: u64| ArtifactRef {
        path: ProjectRelativePath::new(format!("transcript/{sequence}.json")).unwrap(),
        content_hash: ContentHash::sha256(sequence.to_string().as_bytes()),
        media_type: Some("application/json".into()),
    };
    for sequence in 1..=2 {
        store
            .commit_transcript(
                CommandId::new(),
                run,
                artifact(sequence),
                sequence,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    }

    let first = store.transcript_page(project, run, None, 1, 4096).unwrap();
    assert_eq!(first.high_water_sequence, Some(2));
    assert_eq!(
        first
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![1]
    );
    let cursor = first
        .next_cursor
        .expect("second record remains in this snapshot");

    store
        .commit_transcript(
            CommandId::new(),
            run,
            artifact(3),
            3,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    drop(operation);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let second = reopened
        .transcript_page(project, run, Some(cursor), 1, 4096)
        .unwrap();
    assert_eq!(second.snapshot_cursor, first.snapshot_cursor);
    assert_eq!(second.high_water_sequence, Some(2));
    assert_eq!(
        second
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![2]
    );
    assert!(second.next_cursor.is_none());
    assert!(matches!(
        reopened.transcript_page(other_project, run, Some(cursor), 1, 4096),
        Err(StoreError::InvalidTranscriptCursor)
    ));
    let rewind_cursor = TranscriptCursor::new(
        project,
        run,
        None,
        first
            .high_water_sequence
            .expect("transcript has a high-water sequence"),
        first.snapshot_cursor,
    );
    assert!(matches!(
        reopened.transcript_page(project, run, Some(rewind_cursor), 1, 4096),
        Err(StoreError::InvalidTranscriptCursor)
    ));
    assert!(matches!(
        reopened.transcript_page(project, run, None, 1, 1),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn policy_command_replays_after_reopen_and_keeps_runtime_effectiveness_unknown() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let command = CommandId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let receipt = store
        .set_seat_delivery_policy(command, project, seat, None, 0, DeliveryPolicy::Paused)
        .unwrap();
    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    let delivery = &snapshot.seats[0].delivery;
    assert_eq!(
        delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Paused)
    );
    assert_eq!(delivery.control_revision, ViewAvailability::Available(1));
    assert_eq!(delivery.effective_guard, DeliveryGuardState::Unknown);
    assert_eq!(delivery.quiescence, hull_core::QuiescenceState::Unknown);
    assert_eq!(snapshot.cursor, receipt.last_cursor.unwrap());
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .set_seat_delivery_policy(command, project, seat, None, 0, DeliveryPolicy::Paused)
            .unwrap(),
        receipt
    );
    assert!(matches!(
        reopened.set_seat_delivery_policy(
            command,
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        reopened.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic
        ),
        Err(StoreError::RecoveryBlocked)
    ));
}

#[test]
fn held_delivery_replay_survives_reopen_without_auto_flush() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let input = HeldDeliveryInput {
        id: HeldDeliveryId::new(),
        project,
        seat,
        expected_generation: None,
        source: HeldDeliverySource {
            actor: Actor::User,
            command: CommandId::new(),
        },
        payload: payload(),
        reason: HeldDeliveryReason::ControlStateUnknown,
        expected_control_revision: 0,
    };
    let record_command = CommandId::new();
    let record_receipt = store
        .record_held_delivery(record_command, input.clone())
        .unwrap();
    assert_eq!(
        store.seat_view_snapshot(project, 10).unwrap().seats[0]
            .delivery
            .held_delivery_count,
        ViewAvailability::Available(1)
    );
    let page = store.held_delivery_page(project, seat, None, 10).unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, input.id);
    assert_eq!(page.records[0].original_generation, None);
    assert_eq!(
        page.records[0].payload.content_hash,
        input.payload.content_hash
    );
    assert!(page.next_cursor.is_none());
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .record_held_delivery(record_command, input.clone())
            .unwrap(),
        record_receipt
    );
    let record = reopened
        .held_delivery_page(project, seat, None, 10)
        .unwrap()
        .records
        .remove(0);
    assert!(matches!(record.disposition, HeldDeliveryDisposition::Held));
}

#[test]
fn held_delivery_retirement_is_audited_without_auto_flush() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let input = HeldDeliveryInput {
        id: HeldDeliveryId::new(),
        project,
        seat,
        expected_generation: None,
        source: HeldDeliverySource {
            actor: Actor::User,
            command: CommandId::new(),
        },
        payload: payload(),
        reason: HeldDeliveryReason::ControlStateUnknown,
        expected_control_revision: 0,
    };
    store
        .record_held_delivery(CommandId::new(), input.clone())
        .unwrap();
    let reopened = store;
    let record = reopened
        .held_delivery_page(project, seat, None, 10)
        .unwrap()
        .records
        .remove(0);
    let retire_command = CommandId::new();
    let retire_receipt = reopened
        .retire_held_delivery(RetireHeldDeliveryInput {
            command_id: retire_command,
            project,
            seat,
            delivery: input.id,
            expected_revision: record.revision,
            actor: Actor::User,
            reason: HeldDeliveryRetirementReason::UserDiscarded,
        })
        .unwrap();
    assert_eq!(
        reopened.seat_view_snapshot(project, 10).unwrap().seats[0]
            .delivery
            .held_delivery_count,
        ViewAvailability::Available(0)
    );
    assert_eq!(
        reopened
            .held_delivery_page(project, seat, None, 10)
            .unwrap()
            .records
            .len(),
        0
    );
    assert_eq!(
        reopened
            .retire_held_delivery(RetireHeldDeliveryInput {
                command_id: retire_command,
                project,
                seat,
                delivery: input.id,
                expected_revision: record.revision,
                actor: Actor::User,
                reason: HeldDeliveryRetirementReason::UserDiscarded,
            },)
            .unwrap(),
        retire_receipt
    );
    let events = reopened
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::HeldDeliveryRecorded { record } if record.id == input.id
    )));
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::HeldDeliveryRetired { delivery, .. } if *delivery == input.id
    )));
}

#[test]
fn generation_control_revision_and_record_revision_are_atomic_preconditions() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);

    assert!(matches!(
        store.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            Some(Generation::FIRST),
            0,
            DeliveryPolicy::Paused
        ),
        Err(StoreError::StaleFence)
    ));
    let input = HeldDeliveryInput {
        id: HeldDeliveryId::new(),
        project,
        seat,
        expected_generation: None,
        source: HeldDeliverySource {
            actor: Actor::User,
            command: CommandId::new(),
        },
        payload: payload(),
        reason: HeldDeliveryReason::ControlStateUnknown,
        expected_control_revision: 1,
    };
    assert!(matches!(
        store.record_held_delivery(CommandId::new(), input),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        store
            .held_delivery_page(project, seat, None, 10)
            .unwrap()
            .records
            .len(),
        0
    );
}

#[test]
fn active_generation_is_not_equivalent_to_no_occupant() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let fence = super::test_acquire_owner(
        &store,
        project,
        seat,
        "delivery-control-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    )
    .unwrap()
    .fence;

    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            Some(fence.generation),
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    assert!(matches!(
        store.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            1,
            DeliveryPolicy::Automatic,
        ),
        Err(StoreError::StaleFence)
    ));
}

#[test]
fn schema_ten_migrates_additively_without_changing_roster_or_event_cursor() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let before = store.seat_view_snapshot(project, 10).unwrap();
    let before_events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    drop(store);

    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
             DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
             DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;
             DROP TABLE seat_turn_limits;
             DROP TABLE held_deliveries;
             DROP TABLE seat_delivery_controls;
             DROP TABLE seat_control_sessions;
             DROP TABLE work_outcomes;
             DROP TABLE work_acceptances;
             DROP TABLE work_evidence;
             DROP TABLE work_intents;
             DROP TABLE slices;
             DROP TABLE missions;
             DROP TABLE decision_snapshots;
             DROP TABLE routine_occurrences;
             DROP TABLE routine_revisions;
             DROP TABLE routines;
             DROP TABLE seat_todo_plans;
             DROP TABLE work_execution_inputs;
             DROP TABLE user_model_revisions;
             DROP TABLE user_model_episodes;
             DROP TABLE user_behavior_cursors;
             DROP TABLE user_model_sources;
             DROP TABLE user_model_aggregates;
             DROP TABLE context_compaction_checkpoints;
             DROP INDEX seats_by_project_pod;
             ALTER TABLE seats DROP COLUMN pod_id;
             DROP INDEX pods_by_project_created;
             DROP TABLE pods;
             DROP INDEX projects_by_archive_order;
             ALTER TABLE projects DROP COLUMN archived_at;
             ALTER TABLE projects DROP COLUMN sort_order;
             ALTER TABLE projects DROP COLUMN root;
             ALTER TABLE queue_items DROP COLUMN blocked_reason;
             ALTER TABLE queue_items DROP COLUMN handoff_context_json;
             DROP TABLE host_conversation_draft;
             DROP TABLE host_conversation_turns;
             DROP INDEX manual_compact_caller_requests_by_seat;
             DROP TABLE manual_compact_caller_requests;
             DROP TABLE routine_send_command_reservations;
             DROP TABLE routine_send_operations;
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=10;",
            )
            .unwrap();
    }

    let migrated = Store::open(&database).unwrap();
    let after = migrated.seat_view_snapshot(project, 10).unwrap();
    let after_events = migrated
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(after.seats, before.seats);
    assert_eq!(after.cursor, before.cursor);
    assert_eq!(after_events, before_events);
    assert_eq!(
        after.seats[0].delivery.held_delivery_count,
        ViewAvailability::Available(0)
    );
    assert_eq!(
        after.seats[0].delivery.control_revision,
        ViewAvailability::Available(0)
    );
}
