use super::*;
use hull_core::{
    ArtifactRef, CommandId, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    Occurrence, OccurrenceId, OccurrenceKey, OccurrenceTiming, ProjectId, ProjectRelativePath,
    Recurrence, RoutineDefinition, RoutineRevision, Scope, SeatId, TaskId, WakeId,
};
use std::path::PathBuf;

struct Fixture {
    _directory: tempfile::TempDir,
    database: PathBuf,
    store: Store,
    project: ProjectId,
    payload: ArtifactRef,
    input: Occurrence,
}

fn fixture() -> Fixture {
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
    let payload = ArtifactRef {
        path: ProjectRelativePath::new(".hull/work-inputs/plan.json").unwrap(),
        content_hash: ContentHash::sha256(b"authored work input"),
        media_type: Some("application/json".to_owned()),
        integrity_commitment: None,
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
            scheduled_at: Timestamp::now(),
            definition: definition.clone(),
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
        payload,
        input,
    }
}

impl Fixture {
    fn run_now(&self, input: Occurrence) -> Result<Occurrence, StoreError> {
        self.store.run_routine_now(input, self.project)
    }

    fn admit_scheduled(
        &self,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<Occurrence, StoreError> {
        self.store.admit_scheduled_occurrence(input, self.project)
    }
}

#[test]
fn run_now_accepts_a_long_outcome_and_uses_a_bounded_title() {
    let fixture = fixture();
    let routine = fixture.input.routine;
    let mut definition = fixture
        .store
        .routine(fixture.project, routine)
        .unwrap()
        .unwrap()
        .definition;
    definition.revision = RoutineRevision::new(2).unwrap();
    definition.work.outcome = "x".repeat(300);
    definition.next_due = None;
    fixture
        .store
        .edit_routine(EditRoutineInput {
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: definition.clone(),
        })
        .unwrap();
    let mut input = fixture.input.clone();
    input.routine_revision = definition.revision;
    let task = input.task.unwrap();
    fixture.run_now(input).unwrap();
    let snapshot = fixture
        .store
        .work_snapshot(fixture.project, task, 8)
        .unwrap();
    assert_eq!(snapshot.title, format!("{}…", "x".repeat(256)));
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

fn scheduled_input(
    fixture: &Fixture,
    due: NextDue,
    scheduled_at: Timestamp,
) -> AdmitScheduledOccurrenceInput {
    AdmitScheduledOccurrenceInput {
        expected_due: due.clone(),
        following_due: None,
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
            wake: Some(WakeId::new()),
            run: None,
            created_at: scheduled_at,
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
    let expected_revision = item.definition.revision;
    let input = DeleteOwnRoutineInput {
        project,
        seat,
        run,
        routine,
        expected_revision,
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
#[expect(
    clippy::too_many_lines,
    reason = "The test verifies caller identities and every persisted record for one complete occurrence."
)]
fn run_now_preserves_caller_ids_and_persists_the_complete_occurrence() {
    let fixture = fixture();
    let original = fixture.run_now(fixture.input.clone()).unwrap();
    assert_eq!(original, fixture.input);
    let definition = fixture
        .store
        .routine(fixture.project, fixture.input.routine)
        .unwrap()
        .unwrap();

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
    ] {
        assert_eq!(persisted_count(&fixture.store, table, column, &id), 1);
    }
    let persisted_task: (String, String, String, String) = fixture
        .store
        .with_connection(|connection| {
            connection
                .query_row(
                    "SELECT owner,outcome,done_condition,execution_input_json FROM tasks WHERE id=?1",
                    [fixture.input.task.unwrap().to_string()],
                    |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
                )
                .map_err(StoreError::from)
        })
        .unwrap();
    assert_eq!(persisted_task.0, definition.definition.target.to_string());
    assert_eq!(persisted_task.1, definition.definition.work.outcome);
    assert_eq!(persisted_task.2, definition.definition.work.done_condition);
    assert_eq!(
        serde_json::from_str::<ArtifactRef>(&persisted_task.3).unwrap(),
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
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert_eq!(persisted_occurrence(&reopened, original.id), original);
    let task = original.task.unwrap();
    let task_snapshot = reopened.work_snapshot(fixture.project, task, 50).unwrap();
    assert_eq!(task_snapshot.task, task);
    assert_eq!(
        task_snapshot.outcome.as_deref(),
        Some(definition.definition.work.outcome.as_str())
    );
    assert_eq!(
        task_snapshot.done_condition.as_deref(),
        Some(definition.definition.work.done_condition.as_str())
    );
    assert_eq!(task_snapshot.owner, definition.definition.target);
    assert_eq!(task_snapshot.state, crate::TaskState::Pending);
    assert_eq!(task_snapshot.blocked_reason, None);
    assert_eq!(
        task_snapshot.execution_input.as_ref().unwrap().artifact,
        fixture.payload
    );
    let active_work = reopened.project_active_work(fixture.project).unwrap();
    let admitted = active_work
        .items
        .iter()
        .find(|candidate| candidate.task == task)
        .expect("reopened routine task remains admitted as active work");
    assert_eq!(admitted.title, "routine work completed");
    assert_eq!(
        admitted.pending_obligations,
        Ok(hull_core::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![definition.definition.target],
        })
    );
    assert_eq!(
        reopened
            .task_execution_input(fixture.project, task)
            .unwrap(),
        Some(fixture.payload.clone())
    );
    let wake = reopened
        .pending_wakes_due(fixture.project, hull_core::Timestamp::now(), 10)
        .unwrap()
        .into_iter()
        .find(|wake| Some(wake.id) == original.wake)
        .unwrap();
    assert_eq!(
        wake.target,
        hull_core::WakeTarget::Project {
            project: fixture.project,
            task,
            seat: definition.definition.target
        }
    );
    assert_eq!(
        persisted_count(
            &reopened,
            "routine_occurrences",
            "occurrence_key_json",
            &serde_json::to_string(&fixture.input.key).unwrap()
        ),
        1
    );
}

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
    missing_scheduled_task.occurrence.task = None;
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
