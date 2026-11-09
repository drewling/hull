use super::*;
use hull_core::{
    ArtifactRef, CommandId, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    Occurrence, OccurrenceId, OccurrenceKey, OccurrenceTiming, ProjectId, ProjectRelativePath,
    QueueItemId, Recurrence, RoutineDefinition, RoutineRevision, Scope, SeatId, SourceRevision,
    TaskId, WakeId,
};
use std::path::PathBuf;

struct Fixture {
    _directory: tempfile::TempDir,
    database: PathBuf,
    store: Store,
    project: ProjectId,
    payload: ArtifactRef,
    input: RunRoutineNowInput,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("routine-run-now.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Routine project")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Routine seat", "worker")
        .unwrap();

    let routine = RoutineId::new();
    let at = Timestamp::now();
    let payload = ArtifactRef {
        path: ProjectRelativePath::new(".hull/work-inputs/plan.json").unwrap(),
        content_hash: ContentHash::sha256(b"authored work input"),
        media_type: Some("application/json".to_owned()),
    };
    let scope = Scope::new(project, None, None).unwrap();
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target: seat,
        work: hull_core::PinnedRoutineWork {
            outcome: "routine work completed".to_owned(),
            done_condition: "completion is recorded".to_owned(),
            payload: payload.clone(),
            source_revision: SourceRevision::new(
                ProjectRelativePath::new("plans/source.md").unwrap(),
                ContentHash::sha256(b"source revision"),
            ),
        },
        recurrence: Recurrence::OneOff { at },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision: RoutineRevision::FIRST,
                at,
            },
            resolved_at: Some(at),
        }),
    };
    store
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: Timestamp::now(),
            definition: definition.clone(),
        })
        .unwrap();

    let command_id = CommandId::new();
    let requested_at = Timestamp::now();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    let wake = WakeId::new();
    let occurrence = Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::RunNow {
            command: command_id,
        },
        routine,
        routine_revision: RoutineRevision::FIRST,
        timing: OccurrenceTiming::RunNow { requested_at },
        disposition: OccurrenceDisposition::Pending,
        task: Some(task),
        obligation: Some(obligation),
        wake: Some(wake),
        run: None,
        created_at: requested_at,
        delivered_at: None,
        started_at: None,
        finished_at: None,
        result: None,
    };
    let input = RunRoutineNowInput {
        command_id,
        routine,
        expected_revision: RoutineRevision::FIRST,
        requested_at,
        occurrence,
        title: "Run the routine now".to_owned(),
    };
    Fixture {
        _directory: directory,
        database,
        store,
        project,
        payload,
        input,
    }
}

impl Fixture {
    fn run_now(&self, input: RunRoutineNowInput) -> Result<Occurrence, StoreError> {
        self.store.run_routine_now(input, self.project)
    }

    fn admit_scheduled(
        &self,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<Occurrence, StoreError> {
        self.store.admit_scheduled_occurrence(input, self.project)
    }
}

fn start_routine_run(fixture: &Fixture) -> (Occurrence, RunId, SeatId) {
    let outcome = fixture.run_now(fixture.input.clone()).unwrap();
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1;
    fixture
        .store
        .mark_wake_delivered(fixture.project, outcome.wake.unwrap())
        .unwrap();
    let seat = routine.definition.target;
    let run = RunId::new();
    fixture
        .store
        .begin_run(hull_core::RunContext::new(
            run,
            outcome.task.unwrap(),
            routine.definition.scope,
            seat,
            Vec::new(),
        ))
        .unwrap();
    (outcome, run, seat)
}

fn persisted_occurrence(store: &Store, id: OccurrenceId) -> Occurrence {
    store
        .with_connection(|connection| {
            let json: String = connection.query_row(
                "SELECT occurrence_json FROM routine_occurrences WHERE occurrence_id=?1",
                [id.to_string()],
                |row| row.get(0),
            )?;
            Ok(serde_json::from_str(&json)?)
        })
        .unwrap()
}

#[test]
fn seat_created_routines_require_the_run_owner_and_persist_the_definition() {
    let fixture = fixture();
    let (_, run, seat) = start_routine_run(&fixture);
    let (project, existing) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let routine = RoutineId::new();
    let at = Timestamp::from_utc(Timestamp::now().as_utc() + chrono::Duration::minutes(5));
    let mut definition = existing.definition;
    definition.id = routine;
    definition.recurrence = Recurrence::OneOff { at };
    definition.next_due = Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff {
            routine,
            revision: RoutineRevision::FIRST,
            at,
        },
        resolved_at: Some(at),
    });
    let input = CreateRoutineInput {
        command_id: CommandId::new(),
        scheduled_at: Timestamp::now(),
        definition: definition.clone(),
    };
    fixture
        .store
        .create_routine_for_seat(input, run, seat)
        .unwrap();
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert_eq!(
        reopened
            .routine(project, routine)
            .unwrap()
            .unwrap()
            .definition,
        definition
    );
    assert!(
        reopened
            .events_after(project, hull_core::EventCursor::ZERO, 10_000)
            .unwrap()
            .events
            .iter()
            .any(|event| event.actor == Actor::Seat(seat)
                && matches!(
                    &event.event,
                    DomainEvent::RoutineCreated { definition } if definition.id == routine
                ))
    );

    let other_seat = SeatId::new();
    reopened
        .create_seat(CommandId::new(), project, other_seat, "Other", "worker")
        .unwrap();
    assert!(matches!(
        reopened.create_routine_for_seat(
            CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition,
            },
            run,
            other_seat,
        ),
        Err(StoreError::WrongOwner)
    ));
}

fn scheduled_input(
    fixture: &Fixture,
    due: NextDue,
    scheduled_at: Timestamp,
) -> AdmitScheduledOccurrenceInput {
    AdmitScheduledOccurrenceInput {
        command_id: CommandId::new(),
        routine: fixture.input.routine,
        expected_revision: RoutineRevision::FIRST,
        expected_due: due.clone(),
        following_due: None,
        scheduled_at,
        occurrence: Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::Scheduled(due.nominal),
            routine: fixture.input.routine,
            routine_revision: RoutineRevision::FIRST,
            timing: OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved {
                    scheduled_for: due.resolved_at.unwrap(),
                    offset_seconds: 0,
                },
            },
            disposition: OccurrenceDisposition::Pending,
            task: Some(TaskId::new()),
            obligation: Some(QueueItemId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: scheduled_at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        },
        history: Vec::new(),
    }
}

fn persisted_count(store: &Store, table: &str, column: &str, value: &str) -> i64 {
    // Table and column are test-only constants selected by each call site.
    store
        .with_connection(|connection| {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE {column}=?1");
            connection
                .query_row(&sql, [value], |row| row.get(0))
                .map_err(StoreError::from)
        })
        .unwrap()
}

#[test]
fn routine_reads_and_mutations_preserve_revision_and_pause_state_across_reopen() {
    let fixture = fixture();
    let routine = fixture.input.routine;
    let project = fixture.project;

    fixture
        .store
        .set_routine_paused(SetRoutinePausedInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: RoutineRevision::FIRST,
            paused_at: Timestamp::now(),
            paused: true,
        })
        .unwrap();
    let paused = fixture.store.routine(project, routine).unwrap().unwrap();
    assert!(!paused.definition.enabled);
    assert_eq!(paused.definition.paused_ranges.len(), 1);

    let resumed_at = Timestamp::now();
    fixture
        .store
        .set_routine_paused(SetRoutinePausedInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: RoutineRevision::FIRST,
            paused_at: resumed_at,
            paused: false,
        })
        .unwrap();

    let mut revision = fixture
        .store
        .routine(project, routine)
        .unwrap()
        .unwrap()
        .definition;
    assert!(revision.enabled);
    assert_eq!(revision.paused_ranges[0].resumed_at, Some(resumed_at));
    revision.revision = RoutineRevision::new(2).unwrap();
    revision.work.outcome = "updated routine work".to_owned();
    revision.next_due = None;
    fixture
        .store
        .edit_routine(EditRoutineInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: revision.clone(),
        })
        .unwrap();
    assert!(matches!(
        fixture.store.edit_routine(EditRoutineInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: revision.clone(),
        }),
        Err(StoreError::RevisionConflict)
    ));

    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let persisted = reopened.routine(project, routine).unwrap().unwrap();
    assert_eq!(persisted.definition, revision);
}

#[test]
fn own_routine_deletion_is_seat_scoped_and_records_one_domain_event() {
    let fixture = fixture();
    let (_, run, _) = start_routine_run(&fixture);
    let (project, item) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let seat = item.definition.target;
    let routine = item.definition.id;
    let expected_revision = item.definition.revision;
    let command_id = CommandId::new();

    assert!(matches!(
        fixture.store.delete_own_routine(DeleteOwnRoutineInput {
            command_id: CommandId::new(),
            project,
            seat: SeatId::new(),
            run,
            routine,
            expected_revision,
        }),
        Err(StoreError::RoutineNotFound)
    ));
    assert!(
        fixture
            .store
            .routine(project, routine)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_none()
    );

    let input = DeleteOwnRoutineInput {
        command_id,
        project,
        seat,
        run,
        routine,
        expected_revision,
    };
    fixture.store.delete_own_routine(input).unwrap();
    assert!(
        fixture
            .store
            .routine(project, routine)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    );

    let deletion_events = fixture
        .store
        .events_after(project, hull_core::EventCursor::ZERO, 10_000)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| matches!(
            &event.event,
            hull_core::DomainEvent::RoutineDeleted { routine: deleted, .. } if *deleted == routine
        ))
        .collect::<Vec<_>>();
    assert_eq!(deletion_events.len(), 1);
    assert_eq!(deletion_events[0].actor, hull_core::Actor::Seat(seat));
    assert_eq!(deletion_events[0].correlation, command_id);
}

mod scheduled;

#[test]
#[allow(clippy::too_many_lines)] // One integration test deliberately verifies the complete persisted graph.
fn run_now_preserves_caller_ids_and_persists_the_complete_occurrence() {
    let fixture = fixture();
    let original = fixture.run_now(fixture.input.clone()).unwrap();
    assert_eq!(original, fixture.input.occurrence);

    for (table, column, id) in [
        (
            "tasks",
            "id",
            fixture.input.occurrence.task.unwrap().to_string(),
        ),
        (
            "queue_items",
            "id",
            fixture.input.occurrence.obligation.unwrap().to_string(),
        ),
        (
            "wake_intents",
            "id",
            fixture.input.occurrence.wake.unwrap().to_string(),
        ),
        (
            "routine_occurrences",
            "occurrence_id",
            fixture.input.occurrence.id.to_string(),
        ),
    ] {
        assert_eq!(persisted_count(&fixture.store, table, column, &id), 1);
    }
    assert_eq!(
        persisted_count(
            &fixture.store,
            "work_intents",
            "task_id",
            &fixture.input.occurrence.task.unwrap().to_string(),
        ),
        1
    );
    assert_eq!(
        persisted_count(
            &fixture.store,
            "work_execution_inputs",
            "task_id",
            &fixture.input.occurrence.task.unwrap().to_string(),
        ),
        1
    );
    let pinned_event_count: i64 = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT COUNT(*) FROM events
                     WHERE json_extract(payload,'$.aggregate.kind')='task'
                       AND json_extract(payload,'$.aggregate.id')=?1
                       AND json_extract(payload,'$.event.kind')='work_execution_input_pinned'",
                    [fixture.input.occurrence.task.unwrap().to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(pinned_event_count, 1);
    let persisted_payload: String = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT artifact_json FROM work_execution_inputs WHERE task_id=?1",
                    [fixture.input.occurrence.task.unwrap().to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(
        serde_json::from_str::<ArtifactRef>(&persisted_payload).unwrap(),
        fixture.payload
    );

    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert_eq!(persisted_occurrence(&reopened, original.id), original);
    assert_eq!(
        persisted_count(
            &reopened,
            "routine_occurrences",
            "command_id",
            &fixture.input.command_id.to_string()
        ),
        1
    );
}

#[test]
fn run_now_rolls_back_every_write_when_occurrence_insert_fails() {
    let fixture = fixture();
    fixture
        .store
        .with_connection(|connection| {
            connection
                .execute_batch(
                    "CREATE TRIGGER fail_run_now_occurrence
                     BEFORE INSERT ON routine_occurrences
                     BEGIN SELECT RAISE(ABORT,'injected occurrence insert failure'); END;",
                )
                .map_err(StoreError::from)
        })
        .unwrap();

    assert!(fixture.run_now(fixture.input.clone()).is_err());
    for (table, column, id) in [
        (
            "tasks",
            "id",
            fixture.input.occurrence.task.unwrap().to_string(),
        ),
        (
            "queue_items",
            "id",
            fixture.input.occurrence.obligation.unwrap().to_string(),
        ),
        (
            "wake_intents",
            "id",
            fixture.input.occurrence.wake.unwrap().to_string(),
        ),
        (
            "routine_occurrences",
            "occurrence_id",
            fixture.input.occurrence.id.to_string(),
        ),
        (
            "routine_occurrences",
            "command_id",
            fixture.input.command_id.to_string(),
        ),
        (
            "work_intents",
            "task_id",
            fixture.input.occurrence.task.unwrap().to_string(),
        ),
        (
            "work_execution_inputs",
            "task_id",
            fixture.input.occurrence.task.unwrap().to_string(),
        ),
    ] {
        assert_eq!(persisted_count(&fixture.store, table, column, &id), 0);
    }
    let task_events: i64 = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT COUNT(*) FROM events
                     WHERE (json_extract(payload,'$.aggregate.kind')='task'
                            AND json_extract(payload,'$.aggregate.id')=?1)
                        OR (json_extract(payload,'$.aggregate.kind')='queue_item'
                            AND json_extract(payload,'$.aggregate.id')=?2)",
                    rusqlite::params![
                        fixture.input.occurrence.task.unwrap().to_string(),
                        fixture.input.occurrence.obligation.unwrap().to_string(),
                    ],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(task_events, 0);
}
