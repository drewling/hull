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
        .create_project(
            CommandId::new(),
            project,
            "Routine project",
            std::path::Path::new("/project"),
        )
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
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project: routine.definition.scope.project(),
                task: outcome.task.unwrap(),
            },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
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
    let other_seat = SeatId::new();
    fixture
        .store
        .create_seat(CommandId::new(), project, other_seat, "Other", "worker")
        .unwrap();
    let mut foreign_definition = definition.clone();
    foreign_definition.id = RoutineId::new();
    foreign_definition.target = other_seat;
    if let Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff { routine, .. },
        ..
    }) = &mut foreign_definition.next_due
    {
        *routine = foreign_definition.id;
    }
    assert!(matches!(
        fixture.store.create_routine_for_seat(
            CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: foreign_definition,
            },
            run,
            seat,
        ),
        Err(StoreError::WrongOwner)
    ));

    assert!(matches!(
        fixture.store.create_routine_for_seat(
            CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: definition.clone(),
            },
            run,
            seat,
        ),
        Err(StoreError::RoutineAlreadyExists)
    ));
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
    let (project, item) = fixture
        .store
        .routine_with_project(routine)
        .unwrap()
        .unwrap();
    assert_eq!(item.definition.id, routine);
    assert_eq!(
        fixture.store.routine(project, routine).unwrap(),
        Some(item.clone())
    );
    let page = fixture.store.list_routines(project, 0, 1).unwrap();
    assert_eq!(page.routines, vec![item.clone()]);
    assert_eq!(page.next_offset, None);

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
    let mut paused = fixture.store.routine(project, routine).unwrap().unwrap();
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
    paused = fixture.store.routine(project, routine).unwrap().unwrap();
    assert!(paused.definition.enabled);
    assert_eq!(
        paused.definition.paused_ranges[0].resumed_at,
        Some(resumed_at)
    );

    let mut revision = paused.definition;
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
    assert_eq!(
        fixture
            .store
            .routine(project, routine)
            .unwrap()
            .unwrap()
            .definition,
        revision
    );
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

    fixture
        .store
        .delete_routine(DeleteRoutineInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: revision.revision,
            deleted_at: Timestamp::now(),
        })
        .unwrap();
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let deleted = reopened.routine(project, routine).unwrap().unwrap();
    assert!(deleted.deleted_at.is_some());
    assert_eq!(deleted.definition.revision, revision.revision);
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

#[test]
fn own_routine_deletion_uses_run_owner_identity() {
    let fixture = fixture();
    let (_, run, _) = start_routine_run(&fixture);
    let (project, item) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let input = DeleteOwnRoutineInput {
        command_id: CommandId::new(),
        project,
        seat: item.definition.target,
        run,
        routine: item.definition.id,
        expected_revision: item.definition.revision,
    };

    fixture.store.delete_own_routine(input).unwrap();
    assert!(
        fixture
            .store
            .routine(project, item.definition.id)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    );
}

mod scheduled;

#[test]
#[allow(clippy::too_many_lines)] // One integration test deliberately verifies the complete persisted graph.
fn run_now_preserves_caller_ids_and_persists_the_complete_occurrence() {
    let fixture = fixture();
    let original = fixture.run_now(fixture.input.clone()).unwrap();
    assert_eq!(original, fixture.input.occurrence);
    let definition = fixture
        .store
        .routine(fixture.project, fixture.input.routine)
        .unwrap()
        .unwrap();

    for (table, column, id) in [
        (
            "tasks",
            "id",
            fixture.input.occurrence.task.unwrap().to_string(),
        ),
        (
            "tasks",
            "item_id",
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
    let persisted_task: (String, String, String, String, String) = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT item_id,owner,outcome,done_condition,execution_input_json FROM tasks WHERE id=?1",
                    [fixture.input.occurrence.task.unwrap().to_string()],
                    |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(
        persisted_task.0,
        fixture.input.occurrence.obligation.unwrap().to_string()
    );
    assert_eq!(persisted_task.1, definition.target.to_string());
    assert_eq!(persisted_task.2, definition.work.outcome);
    assert_eq!(persisted_task.3, definition.work.done_condition);
    assert_eq!(
        serde_json::from_str::<ArtifactRef>(&persisted_task.4).unwrap(),
        fixture.payload
    );
    let replaced_table_count: i64 = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('queue_items','work_intents','work_execution_inputs','work_evidence','work_outcomes','work_acceptances','work_cancellations')",
                    [],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(replaced_table_count, 0);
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
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert_eq!(persisted_occurrence(&reopened, original.id), original);
    let task = original.task.unwrap();
    let task_snapshot = reopened.work_snapshot(fixture.project, task, 50).unwrap();
    assert_eq!(task_snapshot.task, task);
    assert_eq!(task_snapshot.outcome, definition.work.outcome);
    assert_eq!(task_snapshot.done_condition, definition.work.done_condition);
    assert_eq!(task_snapshot.obligations.len(), 1);
    assert_eq!(
        task_snapshot.obligations[0].id,
        original.obligation.unwrap()
    );
    assert_eq!(task_snapshot.obligations[0].owner, definition.target);
    let active_work = reopened.project_active_work(fixture.project).unwrap();
    let admitted = active_work
        .items
        .iter()
        .find(|candidate| candidate.task == task)
        .expect("reopened routine task remains admitted as active work");
    assert_eq!(admitted.title, fixture.input.title);
    assert_eq!(
        admitted.pending_obligations,
        hull_core::ViewAvailability::Available(crate::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![definition.target],
        })
    );
    assert_eq!(
        reopened
            .task_execution_input(fixture.project, task)
            .unwrap(),
        Some(fixture.payload.clone())
    );
    let wake = reopened
        .wake_history(fixture.project, 10)
        .unwrap()
        .into_iter()
        .find(|wake| Some(wake.id) == original.wake)
        .unwrap();
    assert_eq!(wake.task, task);
    assert_eq!(wake.target, definition.target);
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
fn run_now_rejects_reused_identifiers_even_for_changed_payload() {
    let fixture = fixture();
    let created = fixture.run_now(fixture.input.clone()).unwrap();
    let mut changed = fixture.input.clone();
    changed.title.push('!');
    assert!(matches!(
        fixture.run_now(changed),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));

    let mut task_collision = fixture.input.clone();
    task_collision.command_id = CommandId::new();
    task_collision.occurrence.key = OccurrenceKey::RunNow {
        command: task_collision.command_id,
    };
    task_collision.occurrence.id = OccurrenceId::new();
    task_collision.occurrence.task = created.task;
    task_collision.occurrence.obligation = Some(QueueItemId::new());
    task_collision.occurrence.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.run_now(task_collision),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));

    let mut obligation_collision = fixture.input.clone();
    obligation_collision.command_id = CommandId::new();
    obligation_collision.occurrence.key = OccurrenceKey::RunNow {
        command: obligation_collision.command_id,
    };
    obligation_collision.occurrence.id = OccurrenceId::new();
    obligation_collision.occurrence.task = Some(TaskId::new());
    obligation_collision.occurrence.obligation = created.obligation;
    obligation_collision.occurrence.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.run_now(obligation_collision),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));

    let mut wake_collision = fixture.input.clone();
    wake_collision.command_id = CommandId::new();
    wake_collision.occurrence.key = OccurrenceKey::RunNow {
        command: wake_collision.command_id,
    };
    wake_collision.occurrence.id = OccurrenceId::new();
    wake_collision.occurrence.task = Some(TaskId::new());
    wake_collision.occurrence.obligation = Some(QueueItemId::new());
    wake_collision.occurrence.wake = created.wake;
    assert!(matches!(
        fixture.run_now(wake_collision),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));

    let mut occurrence_collision = fixture.input.clone();
    occurrence_collision.command_id = CommandId::new();
    occurrence_collision.occurrence.key = OccurrenceKey::RunNow {
        command: occurrence_collision.command_id,
    };
    occurrence_collision.occurrence.id = created.id;
    occurrence_collision.occurrence.task = Some(TaskId::new());
    occurrence_collision.occurrence.obligation = Some(QueueItemId::new());
    occurrence_collision.occurrence.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.run_now(occurrence_collision),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));
}

#[test]
fn routine_run_admissions_reject_missing_task_or_obligation_identity() {
    let fixture = fixture();

    let mut missing_task = fixture.input.clone();
    missing_task.occurrence.task = None;
    assert!(matches!(
        fixture.run_now(missing_task),
        Err(StoreError::InvalidRoutine)
    ));

    let mut missing_obligation = fixture.input.clone();
    missing_obligation.occurrence.obligation = None;
    assert!(matches!(
        fixture.run_now(missing_obligation),
        Err(StoreError::InvalidRoutine)
    ));

    let due = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1
        .definition
        .next_due
        .unwrap();
    let mut missing_scheduled_task = scheduled_input(&fixture, due.clone(), Timestamp::now());
    missing_scheduled_task.occurrence.task = None;
    assert!(matches!(
        fixture.admit_scheduled(missing_scheduled_task),
        Err(StoreError::InvalidRoutine)
    ));

    let mut missing_scheduled_obligation = scheduled_input(&fixture, due, Timestamp::now());
    missing_scheduled_obligation.occurrence.obligation = None;
    assert!(matches!(
        fixture.admit_scheduled(missing_scheduled_obligation),
        Err(StoreError::InvalidRoutine)
    ));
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
            "tasks",
            "item_id",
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

    fixture
        .store
        .with_connection(|connection| {
            connection
                .execute_batch("DROP TRIGGER fail_run_now_occurrence;")
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(
        fixture.run_now(fixture.input.clone()).unwrap(),
        fixture.input.occurrence
    );
}
