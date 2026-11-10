use hull_core::{
    AttemptId, AttemptRouteSnapshot, CacheWriteDetails, CommandId, ContentBlock, ContentHash,
    CostAmount, CurrencyCode, EventCursor, Message, MessageId, ProjectId, ProjectRelativePath,
    QueueItemId, Role, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, TerminalReason,
    TokenUsage, TranscriptCursor, UsageRecord, UsageRoute, UsageStatus, ViewAvailability,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[path = "seat_view_acceptance/mission_usage.rs"]
mod mission_usage;
#[path = "usage_pages.rs"]
mod usage_pages;

fn create_roster(store: &Store, project: ProjectId, seats: &[SeatId]) {
    store
        .create_project(
            CommandId::new(),
            project,
            "Roster",
            std::path::Path::new("/project"),
        )
        .unwrap();
    for seat in seats {
        store
            .create_seat(CommandId::new(), project, *seat, "Seat", "builder")
            .unwrap();
    }
}

fn start_usage_attempt(store: &Store, project: ProjectId, seat: SeatId) -> (RunId, AttemptId) {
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
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source.clone()],
        ))
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "anthropic".into(),
                route: "usage-test".into(),
                model: "fixture-model".into(),
                source_revision: source,
                credential_ref: None,
            },
            None,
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
            .all(|seat| seat.last_activity == hull_core::LastActivity::NeverActive)
    );
    for seat in &snapshot.seats {
        assert_eq!(seat.pod, ViewAvailability::Unsupported);
        assert_eq!(seat.execution, hull_core::ExecutionState::Idle);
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

fn begin_seat_run(store: &Store, project: ProjectId, seat: SeatId) -> Result<RunId, StoreError> {
    let task = TaskId::new();
    store.create_task(
        CommandId::new(),
        project,
        task,
        "Execution state",
        QueueItemId::new(),
        seat,
    )?;
    let run = RunId::new();
    let instructions = ProjectRelativePath::new("instructions.md")
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    store.begin_run(RunContext::new(
        run,
        task,
        scope,
        seat,
        vec![SourceRevision::new(
            instructions,
            ContentHash::sha256(b"execution state instructions"),
        )],
    ))?;
    Ok(run)
}

#[test]
fn seat_execution_is_derived_from_its_runs() -> Result<(), StoreError> {
    use hull_core::{ExecutionState, LastActivity, RunState};
    let directory = TempDir::new().map_err(|_| StoreError::MalformedRecord)?;
    let store = Store::open(directory.path().join("hull.sqlite3"))?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, project, &[seat]);
    let view = |store: &Store| -> Result<_, StoreError> {
        Ok(store.seat_view_snapshot(project, 10)?.seats[0].clone())
    };

    assert_eq!(view(&store)?.execution, ExecutionState::Idle);
    assert_eq!(view(&store)?.last_activity, LastActivity::NeverActive);

    let run = begin_seat_run(&store, project, seat)?;
    let running = view(&store)?;
    assert_eq!(running.execution, ExecutionState::Running);
    assert!(matches!(running.last_activity, LastActivity::At(_)));

    store.transition_run(CommandId::new(), run, RunState::Completed, seat)?;
    assert_eq!(view(&store)?.execution, ExecutionState::Idle);

    let run = begin_seat_run(&store, project, seat)?;
    store.transition_run(CommandId::new(), run, RunState::Interrupted, seat)?;
    let interrupted = view(&store)?;
    assert_eq!(interrupted.execution, ExecutionState::Idle);
    assert!(matches!(
        interrupted.attention,
        hull_core::SeatAttention::NeedsAttention { .. }
    ));
    Ok(())
}

#[test]
fn usage_projection_keeps_partial_coverage_currencies_revisions_and_cache_details() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    for (index, (currency, catalog, bucket)) in [("USD", "catalog-b", 5), ("EUR", "catalog-a", 7)]
        .into_iter()
        .enumerate()
    {
        let (run, attempt) = start_usage_attempt(&store, project, seat);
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
        store.record_usage(CommandId::new(), usage, seat).unwrap();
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

    let (_, _) = start_usage_attempt(&store, project, seat);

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

    let (run, attempt) = start_usage_attempt(&store, project, seat);
    let message = |sequence: u64| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("Transcript message {sequence}"),
            }],
        )
    };
    for sequence in 0..=1 {
        store
            .append_transcript(run, attempt, message(sequence))
            .unwrap();
    }

    let first = store.transcript_page(project, run, None, 1, 4096).unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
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
                    sequence: 0,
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
        vec![0]
    );
    let cursor = first
        .next_cursor
        .expect("second record remains in this snapshot");

    store.append_transcript(run, attempt, message(2)).unwrap();
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let second = reopened
        .transcript_page(project, run, Some(cursor), 1, 4096)
        .unwrap();
    assert_eq!(second.snapshot_cursor, first.snapshot_cursor);
    assert_eq!(second.high_water_sequence, Some(1));
    assert_eq!(
        second
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![1]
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
