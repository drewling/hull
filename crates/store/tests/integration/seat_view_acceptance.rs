use hull_core::{
    AttemptId, Message, MissionId, ProjectId, ResponseUsage, Role, RunId, SeatId, TaskId,
    TokenUsage, TranscriptCursor, UsageBy, UsageSubject, UsageTotals,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn create_roster(
    store: &Store,
    root_parent: &std::path::Path,
    project: ProjectId,
    seats: &[SeatId],
) {
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store.create_project(project, "Roster", &root).unwrap();
    for seat in seats {
        store
            .create_seat(project, *seat, "Seat", "builder")
            .unwrap();
    }
}

fn start_usage_attempt(store: &Store, project: ProjectId, seat: SeatId) -> (RunId, AttemptId) {
    let task = TaskId::new();
    store
        .create_task(project, task, "Usage projection", seat)
        .unwrap();
    let run = RunId::new();
    crate::begin_run(
        store,
        run,
        hull_core::RunTarget::Project { project, task },
        seat,
    );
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
    create_roster(&store, directory.path(), project, &[first, second]);
    let before_roster = store.project_roster(project, 10).unwrap();
    let before_wakes = crate::pending_wakes(&store, project).unwrap();
    let connection = rusqlite::Connection::open(&database).unwrap();
    let row_counts = || -> (i64, i64, i64, i64) {
        connection.query_row(
            "SELECT (SELECT COUNT(*) FROM seats), (SELECT COUNT(*) FROM tasks), (SELECT COUNT(*) FROM runs), (SELECT COUNT(*) FROM pending_messages)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap()
    };
    let before_counts = row_counts();

    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    assert_eq!(snapshot.availability, Ok(()));
    assert_eq!(snapshot.seats.len(), 2);
    assert!(snapshot.seats.iter().any(|seat| seat.seat == first));
    assert!(snapshot.seats.iter().any(|seat| seat.seat == second));
    assert!(
        snapshot
            .seats
            .iter()
            .all(|seat| seat.last_activity == hull_core::LastActivity::NeverActive)
    );
    for seat in &snapshot.seats {
        assert_eq!(seat.pod, None);
        assert_eq!(seat.execution, hull_core::ExecutionState::Idle);
        assert_eq!(seat.usage.responses, 0);
    }
    assert_eq!(store.project_roster(project, 10).unwrap(), before_roster);
    assert_eq!(crate::pending_wakes(&store, project).unwrap(), before_wakes);
    assert_eq!(row_counts(), before_counts);
    drop(connection);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let after_reopen = reopened.seat_view_snapshot(project, 10).unwrap();
    assert_eq!(after_reopen.project, snapshot.project);
    assert_eq!(after_reopen.seats, snapshot.seats);
    assert!(after_reopen.observed_at >= snapshot.observed_at);
    assert!(matches!(
        reopened.seat_view_snapshot(project, 1),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
}

fn begin_seat_run(store: &Store, project: ProjectId, seat: SeatId) -> Result<RunId, StoreError> {
    let task = TaskId::new();
    store.create_task(project, task, "Execution state", seat)?;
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
    let directory = TempDir::new()
        .map_err(|_| StoreError::Persistence(hull_store::PersistenceError::MalformedRecord))?;
    let store = Store::open(directory.path().join("hull.sqlite3"))?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_roster(&store, directory.path(), project, &[seat]);
    let view = |store: &Store| -> Result<_, StoreError> {
        Ok(store.seat_view_snapshot(project, 10)?.seats[0].clone())
    };

    assert_eq!(view(&store)?.execution, ExecutionState::Idle);
    assert_eq!(view(&store)?.last_activity, LastActivity::NeverActive);

    let run = begin_seat_run(&store, project, seat)?;
    let running = view(&store)?;
    assert_eq!(running.execution, ExecutionState::Running);
    assert!(matches!(running.last_activity, LastActivity::At(_)));

    // A later tool result advances Last active on the same run; reading the roster does not.
    let result = Message::new(
        hull_core::MessageId::new(),
        Role::Tool,
        vec![hull_core::ContentBlock::ToolResult(
            hull_core::ToolResult::new(
                hull_core::ToolCallId::new(),
                hull_core::ToolOutcome::Success { content: vec![] },
            ),
        )],
    );
    store.append_transcript(run, AttemptId::FIRST, &result)?;
    let saved_at = store
        .transcript_page(Some(project), run, None, 10, 4096)?
        .blocks
        .last()
        .and_then(|block| block.committed_at)
        .map(LastActivity::At);
    let progressed = view(&store)?;
    assert_eq!(Some(progressed.last_activity), saved_at);
    assert_ne!(progressed.last_activity, running.last_activity);
    assert_eq!(view(&store)?.last_activity, progressed.last_activity);

    store.finish_run(run, RunState::Completed, seat, None)?;
    let finished = view(&store)?;
    assert_eq!(finished.execution, ExecutionState::Idle);
    let (LastActivity::At(progressed_at), LastActivity::At(ended_at)) =
        (progressed.last_activity, finished.last_activity)
    else {
        panic!("a run that progressed and ended has an activity time");
    };
    assert!(ended_at > progressed_at);
    assert_eq!(view(&store)?.last_activity, finished.last_activity);

    let run = begin_seat_run(&store, project, seat)?;
    let teammate = SeatId::new();
    store.create_seat(project, teammate, "Teammate", "builder")?;
    let other = begin_seat_run(&store, project, teammate)?;
    assert!(store.list_projects(0, 1)?.projects[0].running);
    store.finish_run(run, RunState::Interrupted, seat, None)?;
    assert!(store.list_projects(0, 1)?.projects[0].running);
    store.finish_run(other, RunState::Completed, teammate, None)?;
    assert!(!store.list_projects(0, 1)?.projects[0].running);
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
                cache_write: (output == 1).then_some(0),
                context_total: (output == 1).then_some(15),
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
    create_roster(&store, directory.path(), project, &[first, second]);
    let (first_mission, second_mission) = (MissionId::new(), MissionId::new());
    store
        .set_seat_model(
            project,
            first,
            hull_core::SeatModelRoute::new("first").unwrap(),
        )
        .unwrap();
    let first_run = start_usage_attempt(&store, project, first);
    let second_run = start_usage_attempt(&store, project, second);
    for (seat, mission, run, usage) in [
        (first, first_mission, first_run, (1, Some(100))),
        (first, first_mission, first_run, (2, None)),
        (second, second_mission, second_run, (4, Some(50))),
    ] {
        record_response(&store, (project, seat, mission), run, usage);
    }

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
    assert_eq!(
        store.mission_usage_totals(project, second_mission).unwrap(),
        mission_totals(second_mission)
    );
    assert_eq!(
        store
            .mission_usage_totals(ProjectId::new(), second_mission)
            .unwrap(),
        UsageTotals::empty(UsageSubject::Mission(second_mission))
    );

    let snapshot = store.seat_view_snapshot(project, 10).unwrap();
    let view = snapshot
        .seats
        .iter()
        .find(|view| view.seat == first)
        .unwrap();
    assert_eq!(view.usage, first_totals);
    drop(store);
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let restored = store.latest_context_reading(first).unwrap().unwrap();
    assert_eq!(
        (restored.run, restored.route_id.as_str()),
        (first_run.0, "route")
    );
    assert_eq!(
        (
            restored.tokens.context_total,
            restored.tokens.cache_read,
            restored.tokens.cache_write
        ),
        (Some(15), Some(5), Some(0))
    );
    assert!(store.latest_context_reading(second).unwrap().is_none());
    store
        .set_seat_model(
            project,
            first,
            hull_core::SeatModelRoute::new("other").unwrap(),
        )
        .unwrap();
    assert!(store.latest_context_reading(first).unwrap().is_none());
    let new_run = start_usage_attempt(&store, project, first);
    record_response(&store, (project, first, first_mission), new_run, (1, None));
    assert_eq!(
        store.latest_context_reading(first).unwrap().unwrap().run,
        new_run.0
    );
    drop(store);
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    let readings = connection.prepare("SELECT reported_cache_read, reported_cache_write, context_total FROM usage ORDER BY id").unwrap()
        .query_map([], |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, Option<i64>>(2)?)))
        .unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(
        readings,
        vec![
            (Some(5), Some(0), Some(15)),
            (Some(5), None, None),
            (Some(5), None, None),
            (Some(5), Some(0), Some(15))
        ]
    );
}

#[test]
fn transcript_pages_freeze_high_water_and_reject_cross_project_cursors() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, directory.path(), project, &[seat]);
    create_roster(&store, directory.path(), other_project, &[SeatId::new()]);

    let (run, attempt) = start_usage_attempt(&store, project, seat);
    let message =
        |sequence: u64| Message::from_text(Role::User, format!("Transcript message {sequence}"));
    for sequence in 0..=1 {
        store
            .append_transcript(run, attempt, &message(sequence))
            .unwrap();
    }

    let first = store
        .transcript_page(Some(project), run, None, 1, 4096)
        .unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
    assert!(first.blocks[0].committed_at.is_some());
    assert_eq!(
        first
            .blocks
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![0]
    );
    let cursor = first
        .next_cursor
        .expect("second record remains in this snapshot");

    store.append_transcript(run, attempt, &message(2)).unwrap();
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let second = reopened
        .transcript_page(Some(project), run, Some(cursor), 1, 4096)
        .unwrap();
    assert_eq!(second.high_water_sequence, Some(1));
    assert_eq!(
        second
            .blocks
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![1]
    );
    assert!(second.next_cursor.is_none());
    assert!(matches!(
        reopened.transcript_page(Some(other_project), run, Some(cursor), 1, 4096),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    let rewind_cursor = TranscriptCursor::new(
        Some(project),
        run,
        None,
        first
            .high_water_sequence
            .expect("transcript has a high-water sequence"),
    );
    assert!(matches!(
        reopened.transcript_page(Some(project), run, Some(rewind_cursor), 1, 4096),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    assert!(matches!(
        reopened.transcript_page(Some(project), run, None, 1, 1),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
}

#[test]
fn seat_view_lists_seats_without_a_pod_first_then_each_pod_with_its_name() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let (builder, lead, reviewer) = (SeatId::new(), SeatId::new(), SeatId::new());
    create_roster(
        &store,
        directory.path(),
        project,
        &[builder, lead, reviewer],
    );
    let (build, review) = (hull_core::PodId::new(), hull_core::PodId::new());
    for (pod, name) in [(review, "Review"), (build, "Build")] {
        store
            .create_pod(hull_core::CreatePodInput {
                project,
                pod,
                name: name.into(),
                actor: hull_core::Actor::User,
            })
            .unwrap();
    }
    for (seat, pod) in [(builder, build), (reviewer, review)] {
        store
            .set_seat_pod(hull_core::SetSeatPodInput {
                project,
                seat,
                pod: Some(pod),
                actor: hull_core::Actor::User,
            })
            .unwrap();
    }

    let seats = store.seat_view_snapshot(project, 10).unwrap().seats;
    let order: Vec<_> = seats
        .iter()
        .map(|seat| (seat.seat, seat.pod.clone().map(|pod| pod.name)))
        .collect();
    assert_eq!(
        order,
        [
            (lead, None),
            (reviewer, Some("Review".to_owned())),
            (builder, Some("Build".to_owned())),
        ]
    );
}
