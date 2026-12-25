use super::*;
use hull_core::{
    CommandId, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey, Occurrence, OccurrenceId,
    OccurrenceKey, OccurrenceTiming, ProjectId, Recurrence, RoutineDefinition, RoutineRevision,
    Scope, SeatId, TaskId, WakeId,
};
use std::path::PathBuf;

struct Fixture {
    _directory: tempfile::TempDir,
    database: PathBuf,
    store: Store,
    project: ProjectId,
    input: Occurrence,
}

fn fixture() -> Fixture {
    fixture_with_report_requested(false)
}

fn fixture_with_report_requested(report_requested: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("routine-run-now.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Routine project", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, seat, "Routine seat", "worker")
        .unwrap();

    let routine = RoutineId::new();
    let at = Timestamp::now();
    let scope = Scope::new(project, None, None).unwrap();
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target: seat,
        work: hull_core::PinnedRoutineWork {
            outcome: "routine work completed".to_owned(),
            done_condition: Some("completion is recorded".to_owned()),
            instruction: "Do the routine work".to_owned(),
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
        report_requested,
    };
    store
        .create_routine(CreateRoutineInput {
            scheduled_at: Timestamp::now(),
            definition,
        })
        .unwrap();

    let command_id = CommandId::new();
    let requested_at = Timestamp::now();
    let task = TaskId::new();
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
        wake: Some(wake),
        run: None,
        created_at: requested_at,
        started_at: None,
        finished_at: None,
        result: None,
    };
    let input = occurrence;
    Fixture {
        _directory: directory,
        database,
        store,
        project,
        input,
    }
}

fn task_delivery_requested(store: &Store, task: TaskId) -> bool {
    store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT delivery_requested FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
        .unwrap()
}

impl Fixture {
    fn run_now(&self, input: Occurrence) -> Result<Occurrence, StoreError> {
        self.store.run_routine_now(input, self.project)
    }

    fn admit_scheduled(
        &self,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<Option<Occurrence>, StoreError> {
        self.store.admit_scheduled_occurrence(input, self.project)
    }
}

#[test]
fn routine_list_keeps_an_active_run_now_visible_after_reopen() {
    let fixture = fixture();
    fixture.run_now(fixture.input.clone()).unwrap();
    assert!(
        fixture
            .store
            .list_routines(fixture.project, 0, 1)
            .unwrap()
            .routines[0]
            .has_active_manual_run
    );

    let mut duplicate = fixture.input.clone();
    duplicate.id = OccurrenceId::new();
    duplicate.task = Some(TaskId::new());
    duplicate.wake = Some(WakeId::new());
    duplicate.key = OccurrenceKey::RunNow {
        command: CommandId::new(),
    };
    assert!(matches!(
        fixture.run_now(duplicate),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(_)))
    ));
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert!(
        reopened
            .list_routines(fixture.project, 0, 1)
            .unwrap()
            .routines[0]
            .has_active_manual_run
    );
}

#[test]
fn a_scheduled_run_does_not_block_run_now() {
    let fixture = fixture();
    let due = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1
        .definition
        .next_due
        .unwrap();
    fixture
        .admit_scheduled(scheduled_input(&fixture, due, Timestamp::now()))
        .unwrap();

    assert!(
        !fixture
            .store
            .list_routines(fixture.project, 0, 1)
            .unwrap()
            .routines[0]
            .has_active_manual_run
    );
    fixture.run_now(fixture.input.clone()).unwrap();
}

fn start_routine_run(fixture: &Fixture) -> (Occurrence, RunId, SeatId) {
    let outcome = fixture.run_now(fixture.input.clone()).unwrap();
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1;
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
    let at = Timestamp::from_utc(
        Timestamp::now()
            .as_utc()
            .checked_add(jiff::SignedDuration::from_mins(5))
            .expect("future routine time fits Jiff's range"),
    )
    .expect("future routine time fits persisted timestamp range");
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
        scheduled_at: Timestamp::now(),
        definition: definition.clone(),
    };
    fixture
        .store
        .create_routine_for_seat(input, run, seat)
        .unwrap();
    let other_project = ProjectId::new();
    let other_root = fixture._directory.path().join("other-project");
    std::fs::create_dir(&other_root).unwrap();
    fixture
        .store
        .create_project(other_project, "Other", &other_root)
        .unwrap();
    let other_seat = SeatId::new();
    fixture
        .store
        .create_seat(other_project, other_seat, "Other", "worker")
        .unwrap();
    let mut foreign_definition = definition.clone();
    foreign_definition.id = RoutineId::new();
    foreign_definition.scope = Scope::of_project(other_project);
    foreign_definition.target = other_seat;
    if let Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff { routine, .. },
        ..
    }) = &mut foreign_definition.next_due
    {
        *routine = foreign_definition.id;
    }
    let other_input = CreateRoutineInput {
        scheduled_at: Timestamp::now(),
        definition: foreign_definition,
    };
    assert!(matches!(
        fixture
            .store
            .create_routine_for_seat(other_input.clone(), run, other_seat),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    let mut missing_target = other_input.clone();
    missing_target.definition.target = SeatId::new();
    assert!(matches!(
        fixture
            .store
            .create_routine_for_seat(missing_target, run, seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let other_routine = other_input.definition.id;
    fixture
        .store
        .create_routine_for_seat(other_input, run, seat)
        .unwrap();

    assert!(matches!(
        fixture.store.create_routine_for_seat(
            CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition: definition.clone(),
            },
            run,
            seat,
        ),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "routine ID already exists"
        )))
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
    assert_eq!(
        reopened
            .routine(other_project, other_routine)
            .unwrap()
            .unwrap()
            .definition
            .target,
        other_seat
    );
}

#[test]
fn seat_can_request_reports_only_for_user_requested_work() {
    let fixture = fixture();
    let (_, run, seat) = start_routine_run(&fixture);
    let (_, existing) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let mut definition = existing.definition;
    definition.id = RoutineId::new();
    definition.report_requested = true;
    if let Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff { routine, .. },
        ..
    }) = &mut definition.next_due
    {
        *routine = definition.id;
    }
    assert!(matches!(
        fixture.store.create_routine_for_seat(
            CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition: definition.clone()
            },
            run,
            seat,
        ),
        Err(StoreError::Routine(crate::RoutineErrorKind::Invalid))
    ));

    fixture
        .store
        .with_connection(|connection| {
            connection.execute(
                "UPDATE tasks SET delivery_requested=1 WHERE id=?1",
                [fixture.input.task.unwrap().to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    fixture
        .store
        .create_routine_for_seat(
            CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition,
            },
            run,
            seat,
        )
        .unwrap();
}

fn scheduled_input(
    fixture: &Fixture,
    due: NextDue,
    scheduled_at: Timestamp,
) -> AdmitScheduledOccurrenceInput {
    AdmitScheduledOccurrenceInput {
        expected_due: due.clone(),
        following_due: None,
        occurrence: Some(Occurrence {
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
            wake: Some(WakeId::new()),
            run: None,
            created_at: scheduled_at,
            started_at: None,
            finished_at: None,
            result: None,
        }),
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
fn editing_report_request_updates_delivery_for_future_routine_runs() {
    let enabled = fixture();
    let mut definition = enabled
        .store
        .routine(enabled.project, enabled.input.routine)
        .unwrap()
        .unwrap()
        .definition;
    definition.revision = RoutineRevision::new(2).unwrap();
    definition.report_requested = true;
    definition.next_due = None;
    enabled
        .store
        .edit_routine(EditRoutineInput {
            routine: enabled.input.routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition,
        })
        .unwrap();
    let mut enabled_input = enabled.input.clone();
    enabled_input.routine_revision = RoutineRevision::new(2).unwrap();
    let enabled_run = enabled.run_now(enabled_input).unwrap();
    assert!(task_delivery_requested(
        &enabled.store,
        enabled_run.task.unwrap()
    ));

    let disabled = fixture_with_report_requested(true);
    let mut definition = disabled
        .store
        .routine(disabled.project, disabled.input.routine)
        .unwrap()
        .unwrap()
        .definition;
    definition.revision = RoutineRevision::new(2).unwrap();
    definition.report_requested = false;
    definition.next_due = None;
    disabled
        .store
        .edit_routine(EditRoutineInput {
            routine: disabled.input.routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition,
        })
        .unwrap();
    let mut disabled_input = disabled.input.clone();
    disabled_input.routine_revision = RoutineRevision::new(2).unwrap();
    let disabled_run = disabled.run_now(disabled_input).unwrap();
    assert!(!task_delivery_requested(
        &disabled.store,
        disabled_run.task.unwrap()
    ));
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
            routine,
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
            routine,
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
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: revision.clone(),
        }),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));

    fixture
        .store
        .delete_routine(DeleteRoutineInput {
            routine,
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
fn own_routine_deletion_is_seat_scoped() {
    let fixture = fixture();
    let (_, run, _) = start_routine_run(&fixture);
    let (project, item) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let seat = item.definition.target;
    let routine = item.definition.id;
    let input = DeleteOwnRoutineInput {
        project,
        seat,
        run,
        routine,
    };
    let deleted = || {
        fixture
            .store
            .routine(project, routine)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    };
    assert!(matches!(
        fixture.store.delete_own_routine(DeleteOwnRoutineInput {
            seat: SeatId::new(),
            ..input.clone()
        }),
        Err(StoreError::Routine(crate::RoutineErrorKind::NotFound))
    ));
    assert!(!deleted());
    fixture.store.delete_own_routine(input).unwrap();
    assert!(deleted());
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
        project,
        seat: item.definition.target,
        run,
        routine: item.definition.id,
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
fn run_now_rejects_reused_identifiers_even_for_changed_payload() {
    let fixture = fixture();
    let created = fixture.run_now(fixture.input.clone()).unwrap();
    let mut changed = fixture.input.clone();
    changed.task = Some(TaskId::new());
    assert!(matches!(
        fixture.run_now(changed),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "a caller-supplied routine run identifier is already in use"
        )))
    ));

    let mut task_collision = fixture.input.clone();
    task_collision.key = OccurrenceKey::RunNow {
        command: CommandId::new(),
    };
    task_collision.id = OccurrenceId::new();
    task_collision.task = created.task;
    task_collision.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.run_now(task_collision),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "a caller-supplied routine run identifier is already in use"
        )))
    ));

    let mut wake_collision = fixture.input.clone();
    wake_collision.key = OccurrenceKey::RunNow {
        command: CommandId::new(),
    };
    wake_collision.id = OccurrenceId::new();
    wake_collision.task = Some(TaskId::new());
    wake_collision.wake = created.wake;
    assert!(matches!(
        fixture.run_now(wake_collision),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "a caller-supplied routine run identifier is already in use"
        )))
    ));

    let mut occurrence_collision = fixture.input.clone();
    occurrence_collision.key = OccurrenceKey::RunNow {
        command: CommandId::new(),
    };
    occurrence_collision.id = created.id;
    occurrence_collision.task = Some(TaskId::new());
    occurrence_collision.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.run_now(occurrence_collision),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "a caller-supplied routine run identifier is already in use"
        )))
    ));
}

#[test]
fn routine_run_admissions_reject_missing_task_identity() {
    let fixture = fixture();

    let mut missing_task = fixture.input.clone();
    missing_task.task = None;
    assert!(matches!(
        fixture.run_now(missing_task),
        Err(StoreError::Routine(crate::RoutineErrorKind::Invalid))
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
    missing_scheduled_task.occurrence.as_mut().unwrap().task = None;
    assert!(matches!(
        fixture.admit_scheduled(missing_scheduled_task),
        Err(StoreError::Routine(crate::RoutineErrorKind::Invalid))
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
        ("tasks", "id", fixture.input.task.unwrap().to_string()),
        (
            "wake_intents",
            "id",
            fixture.input.wake.unwrap().to_string(),
        ),
        (
            "routine_occurrences",
            "occurrence_id",
            fixture.input.id.to_string(),
        ),
        (
            "routine_occurrences",
            "occurrence_key_json",
            serde_json::to_string(&fixture.input.key).unwrap(),
        ),
    ] {
        assert_eq!(persisted_count(&fixture.store, table, column, &id), 0);
    }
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
        fixture.input
    );
}
