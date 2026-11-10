use hull_core::{
    AttemptId, CommandId, ContentBlock, EventCursor, Message, MessageId, MissionId, ProjectId,
    QueueItemId, ResponseUsage, Role, RunId, SeatId, TaskId, TokenUsage, TranscriptCursor, UsageBy,
    UsageSubject, ViewAvailability,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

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
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "fixture-model".to_owned(),
        })
        .unwrap();
    let attempt = AttemptId::FIRST;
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
        assert_eq!(seat.usage.responses, 0);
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
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    })?;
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

    store.finish_run(CommandId::new(), run, RunState::Completed, seat, None)?;
    assert_eq!(view(&store)?.execution, ExecutionState::Idle);

    let run = begin_seat_run(&store, project, seat)?;
    store.finish_run(CommandId::new(), run, RunState::Interrupted, seat, None)?;
    let interrupted = view(&store)?;
    assert_eq!(interrupted.execution, ExecutionState::Idle);
    assert!(matches!(
        interrupted.attention,
        hull_core::SeatAttention::NeedsAttention { .. }
    ));
    Ok(())
}

fn record_response(
    store: &Store,
    (project, seat, mission): (ProjectId, SeatId, MissionId),
    (run, attempt): (RunId, AttemptId),
    (output, cost_microusd): (u64, Option<u64>),
) {
    store
        .record_usage(&ResponseUsage {
            run,
            attempt,
            seat,
            project: Some(project),
            mission: Some(mission),
            model: "fixture-model".to_owned(),
            tokens: TokenUsage {
                input: 10,
                output,
                cache_read: Some(5),
                ..TokenUsage::default()
            },
            cost_microusd,
        })
        .unwrap();
}

#[test]
fn usage_totals_sum_by_seat_and_mission_and_keep_unpriced_responses_visible() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let (first, second) = (SeatId::new(), SeatId::new());
    create_roster(&store, project, &[first, second]);
    let (first_mission, second_mission) = (MissionId::new(), MissionId::new());
    let first_run = start_usage_attempt(&store, project, first);
    let second_run = start_usage_attempt(&store, project, second);
    record_response(
        &store,
        (project, first, first_mission),
        first_run,
        (1, Some(100)),
    );
    record_response(
        &store,
        (project, first, first_mission),
        first_run,
        (2, None),
    );
    record_response(
        &store,
        (project, second, second_mission),
        second_run,
        (4, Some(50)),
    );

    let seats = store.usage_totals(project, UsageBy::Seat).unwrap();
    let seat_totals = |seat| {
        *seats
            .iter()
            .find(|t| t.subject == UsageSubject::Seat(seat))
            .unwrap()
    };
    let first_totals = seat_totals(first);
    assert_eq!(
        (
            first_totals.responses,
            first_totals.priced_responses,
            first_totals.cost_microusd
        ),
        (2, 1, 100)
    );
    assert_eq!(
        (first_totals.input_tokens, first_totals.output_tokens),
        (20, 3)
    );
    assert_eq!(first_totals.cache_hit_percent(), Some(33));
    assert_eq!(seat_totals(second).cost_microusd, 50);

    let missions = store.usage_totals(project, UsageBy::Mission).unwrap();
    let mission_totals = |mission| {
        *missions
            .iter()
            .find(|t| t.subject == UsageSubject::Mission(mission))
            .unwrap()
    };
    assert_eq!(mission_totals(first_mission).responses, 2);
    assert_eq!(mission_totals(second_mission).output_tokens, 4);

    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    let view = snapshot
        .seats
        .iter()
        .find(|view| view.seat == first)
        .unwrap();
    assert_eq!(view.usage, first_totals);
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

    let first = store
        .transcript_page(Some(project), run, None, 1, 4096)
        .unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
    assert!(first.records[0].committed_at.is_some());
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
        .transcript_page(Some(project), run, Some(cursor), 1, 4096)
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
        reopened.transcript_page(Some(other_project), run, Some(cursor), 1, 4096),
        Err(StoreError::InvalidTranscriptCursor)
    ));
    let rewind_cursor = TranscriptCursor::new(
        Some(project),
        run,
        None,
        first
            .high_water_sequence
            .expect("transcript has a high-water sequence"),
        first.snapshot_cursor,
    );
    assert!(matches!(
        reopened.transcript_page(Some(project), run, Some(rewind_cursor), 1, 4096),
        Err(StoreError::InvalidTranscriptCursor)
    ));
    assert!(matches!(
        reopened.transcript_page(Some(project), run, None, 1, 1),
        Err(StoreError::LimitExceeded)
    ));
}
