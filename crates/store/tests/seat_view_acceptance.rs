use hull_core::{
    ArtifactRef, AttemptId, AttemptRouteSnapshot, CacheWriteDetails, CommandId, ContentHash,
    CostAmount, CurrencyCode, DeliveryGuardState, DeliveryPolicy, EventCursor, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision,
    TaskId, TerminalReason, Timestamp, TokenUsage, TranscriptCursor, UsageRecord, UsageRoute,
    UsageStatus, ViewAvailability,
};
use hull_store::{GeneratePayloadHashV1, Store, StoreError};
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

fn start_usage_attempt(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    fence: OwnerFence,
) -> (RunId, AttemptId) {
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
        )
        .unwrap();
    (run, attempt)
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
    assert!(matches!(
        store.begin_run(CommandId::new(), context),
        Err(StoreError::ControlBlocked)
    ));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before
    );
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

    for (index, (currency, catalog, bucket)) in [("USD", "catalog-b", 5), ("EUR", "catalog-a", 7)]
        .into_iter()
        .enumerate()
    {
        let (run, attempt) = start_usage_attempt(&store, project, seat, fence);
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
            .record_usage(CommandId::new(), usage, fence.seat)
            .unwrap();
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

    let (_, _) = start_usage_attempt(&store, project, seat, fence);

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
        )
        .unwrap();

    let artifact = |sequence: u64| ArtifactRef {
        path: ProjectRelativePath::new(format!("transcript/{sequence}.json")).unwrap(),
        content_hash: ContentHash::sha256(sequence.to_string().as_bytes()),
        media_type: Some("application/json".into()),
    };
    for sequence in 1..=2 {
        store
            .commit_transcript(CommandId::new(), run, artifact(sequence), sequence, fence)
            .unwrap();
    }

    let first = store.transcript_page(project, run, None, 1, 4096).unwrap();
    assert_eq!(first.high_water_sequence, Some(2));
    let committed_at = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events
        .iter()
        .find(|envelope| {
            matches!(
                &envelope.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    sequence: 1,
                    ..
                } if *event_run == run
            )
        })
        .map(|envelope| envelope.occurred_at)
        .expect("first transcript commit has a journal timestamp");
    assert_eq!(first.records[0].committed_at, Some(committed_at));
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
        .commit_transcript(CommandId::new(), run, artifact(3), 3, fence)
        .unwrap();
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
    reopened
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            1,
            DeliveryPolicy::Automatic,
        )
        .unwrap();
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
