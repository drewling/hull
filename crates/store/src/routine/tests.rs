use super::*;
use crate::test_support::{add_project, add_seat, begin_run, scalar, sql};
use hull_core::{
    CommandId, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey, Occurrence, OccurrenceId,
    OccurrenceKey, OccurrenceTiming, ProjectId, Recurrence, RoutineDefinition, RoutineRevision,
    Scope, SeatId, TaskId,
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
    let project = add_project(&store);
    let seat = add_seat(&store, project, "Routine seat");

    let routine = RoutineId::new();
    let at = Timestamp::now();
    let scope = Scope::of_project(project);
    let definition = RoutineDefinition {
        runs_started: 0,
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
    let requested = "SELECT delivery_requested FROM tasks WHERE id=?1";
    scalar(store, requested, [task.to_string()])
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

    fn item(&self) -> RoutineListItem {
        self.store
            .routine(self.project, self.input.routine)
            .unwrap()
            .unwrap()
    }

    fn listed(&self) -> RoutineListItem {
        listed(&self.store, self.project)
    }

    fn due(&self) -> NextDue {
        self.item().definition.next_due.unwrap()
    }

    /// Saves revision 2 of the fixture's routine, with no further due time.
    fn edit(&self, change: impl FnOnce(&mut RoutineDefinition)) {
        let mut definition = self.item().definition;
        let expected_due = definition.next_due.take();
        definition.revision = RoutineRevision::new(2).unwrap();
        change(&mut definition);
        self.store
            .edit_routine(EditRoutineInput {
                routine: self.input.routine,
                expected_due,
                expected_revision: RoutineRevision::FIRST,
                scheduled_at: Timestamp::now(),
                definition,
            })
            .unwrap();
    }
}

fn listed(store: &Store, project: ProjectId) -> RoutineListItem {
    store
        .list_routines(project, 0, 1)
        .unwrap()
        .routines
        .remove(0)
}

#[test]
fn routine_list_keeps_an_active_run_now_visible_after_reopen() {
    let fixture = fixture();
    fixture.run_now(fixture.input.clone()).unwrap();
    assert!(fixture.listed().run_now_busy);
    // The seat is told this is the run; the chat shows only the instruction.
    let sql = "SELECT json_extract(input_json,'$[0]') FROM tasks WHERE id=?1";
    let task = fixture.input.task.unwrap().to_string();
    let sent: String = scalar(&fixture.store, sql, [task]);
    let sent: hull_core::Message = serde_json::from_str(&sent).unwrap();
    assert!(
        matches!(sent.content(), [hull_core::ContentBlock::Text { text }]
        if text == "This is your routine running now:\n\nDo the routine work")
    );
    assert_eq!(sent.display_text(), Some("Do the routine work"));

    let mut duplicate = fixture.input.clone();
    duplicate.id = OccurrenceId::new();
    duplicate.task = Some(TaskId::new());
    duplicate.key = OccurrenceKey::RunNow {
        command: CommandId::new(),
    };
    assert!(matches!(
        fixture.run_now(duplicate),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(_)))
    ));
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    assert!(listed(&reopened, fixture.project).run_now_busy);
}

#[test]
fn a_routine_run_waits_for_its_own_turn_and_for_unblocked_work() {
    let fixture = fixture();
    let seat = fixture.item().definition.target;
    // A turn already running on the seat, with work of its own.
    let task = TaskId::new();
    fixture
        .store
        .create_task_with_input(crate::CreateTaskWithInput {
            project: fixture.project,
            task,
            title: "Other".into(),
            owner: seat,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Other",
            )],
        })
        .unwrap();
    // A command-line prompt is a request from the user, so its turn may schedule a report.
    assert!(task_delivery_requested(&fixture.store, task));
    let target = hull_core::RunTarget::Project {
        project: fixture.project,
        task,
    };
    let running = begin_run(&fixture.store, target, seat);
    let queued = fixture
        .run_now(fixture.input.clone())
        .unwrap()
        .task
        .unwrap();
    assert!(!fixture.store.has_waiting_messages(running).unwrap());

    let ready = || fixture.store.ready_continuations().unwrap().len();
    assert_eq!(ready(), 1);
    fixture
        .store
        .set_task_blocked(queued, seat, Some("Waiting on access".into()))
        .unwrap();
    assert_eq!(ready(), 0);
    fixture.store.set_task_blocked(queued, seat, None).unwrap();
    assert_eq!(ready(), 1);
}

#[test]
fn a_scheduled_one_off_does_not_block_run_now() {
    let fixture = fixture();
    fixture
        .admit_scheduled(scheduled_input(&fixture, fixture.due(), Timestamp::now()))
        .unwrap();

    assert!(!fixture.listed().run_now_busy);
    fixture.run_now(fixture.input.clone()).unwrap();
}

fn start_routine_run(fixture: &Fixture) -> (Occurrence, RunId, SeatId) {
    let outcome = fixture.run_now(fixture.input.clone()).unwrap();
    let definition = fixture.item().definition;
    let seat = definition.target;
    let target = hull_core::RunTarget::Project {
        project: fixture.project,
        task: outcome.task.unwrap(),
    };
    let run = begin_run(&fixture.store, target, seat);
    (outcome, run, seat)
}

fn persisted_occurrence(store: &Store, id: OccurrenceId) -> Occurrence {
    let json: String = scalar(
        store,
        "SELECT occurrence_json FROM routine_occurrences WHERE occurrence_id=?1",
        [id.to_string()],
    );
    serde_json::from_str(&json).unwrap()
}

/// Points a copied definition's next one-off due time at its own routine.
fn retarget_due(definition: &mut RoutineDefinition) {
    if let Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff { routine, .. },
        ..
    }) = &mut definition.next_due
    {
        *routine = definition.id;
    }
}

#[test]
fn seat_created_routines_require_the_run_owner_and_persist_the_definition() {
    let fixture = fixture();
    let (_, run, seat) = start_routine_run(&fixture);
    let project = fixture.project;
    let routine = RoutineId::new();
    let at = Timestamp::from_utc(
        Timestamp::now()
            .as_utc()
            .checked_add(jiff::SignedDuration::from_mins(5))
            .expect("future routine time fits Jiff's range"),
    )
    .expect("future routine time fits persisted timestamp range");
    let mut definition = fixture.item().definition;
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
    let other_project = add_project(&fixture.store);
    let other_seat = add_seat(&fixture.store, other_project, "Other");
    let mut foreign_definition = definition.clone();
    foreign_definition.id = RoutineId::new();
    foreign_definition.scope = Scope::of_project(other_project);
    foreign_definition.target = other_seat;
    retarget_due(&mut foreign_definition);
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
    let mut definition = fixture.item().definition;
    definition.id = RoutineId::new();
    definition.report_requested = true;
    retarget_due(&mut definition);
    let input = CreateRoutineInput {
        scheduled_at: Timestamp::now(),
        definition,
    };
    assert!(matches!(
        fixture
            .store
            .create_routine_for_seat(input.clone(), run, seat),
        Err(StoreError::Routine(
            crate::RoutineErrorKind::ReportNotRequested
        ))
    ));

    sql(
        &fixture.store,
        "UPDATE tasks SET delivery_requested=1 WHERE id=?1",
        [fixture.input.task.unwrap().to_string()],
    );
    fixture
        .store
        .create_routine_for_seat(input, run, seat)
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
    let sql = format!("SELECT COUNT(*) FROM {table} WHERE {column}=?1");
    scalar(store, &sql, [value])
}

#[test]
fn editing_report_request_updates_delivery_for_future_routine_runs() {
    for requested in [true, false] {
        let fixture = fixture_with_report_requested(!requested);
        fixture.edit(|definition| definition.report_requested = requested);
        let mut input = fixture.input.clone();
        input.routine_revision = RoutineRevision::new(2).unwrap();
        let task = fixture.run_now(input).unwrap().task.unwrap();
        assert_eq!(task_delivery_requested(&fixture.store, task), requested);
    }
}

#[test]
fn routine_reads_and_mutations_preserve_revision_and_pause_state_across_reopen() {
    let fixture = fixture();
    let routine = fixture.input.routine;
    let project = fixture.project;
    let item = fixture.item();
    assert_eq!(item.definition.id, routine);
    assert_eq!(
        fixture.store.routine_with_project(routine).unwrap(),
        Some((project, item.clone()))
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
    let mut paused = fixture.item();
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
    paused = fixture.item();
    assert!(paused.definition.enabled);
    assert_eq!(
        paused.definition.paused_ranges[0].resumed_at,
        Some(resumed_at)
    );

    let mut revision = paused.definition;
    let expected_due = revision.next_due.take();
    revision.revision = RoutineRevision::new(2).unwrap();
    revision.work.outcome = "updated routine work".to_owned();
    fixture
        .store
        .edit_routine(EditRoutineInput {
            routine,
            expected_due: expected_due.clone(),
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: revision.clone(),
        })
        .unwrap();
    assert_eq!(fixture.item().definition, revision);
    assert!(matches!(
        fixture.store.edit_routine(EditRoutineInput {
            routine,
            expected_due: expected_due.clone(),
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
    let (_, run, seat) = start_routine_run(&fixture);
    let input = DeleteOwnRoutineInput {
        project: fixture.project,
        seat,
        run,
        routine: fixture.input.routine,
    };
    assert!(matches!(
        fixture.store.delete_own_routine(DeleteOwnRoutineInput {
            seat: SeatId::new(),
            ..input.clone()
        }),
        Err(StoreError::Routine(crate::RoutineErrorKind::NotFound))
    ));
    assert!(fixture.item().deleted_at.is_none());
    fixture.store.delete_own_routine(input).unwrap();
    assert!(fixture.item().deleted_at.is_some());
}

mod scheduled;

#[test]
fn run_now_rejects_reused_identifiers_even_for_changed_payload() {
    let fixture = fixture();
    let created = fixture.run_now(fixture.input.clone()).unwrap();
    let mut changed = fixture.input.clone();
    changed.task = Some(TaskId::new());
    // A fresh command and identifiers that reuse exactly one of the admitted run's.
    let reusing = |change: &dyn Fn(&mut Occurrence)| {
        let mut input = fixture.input.clone();
        input.key = OccurrenceKey::RunNow {
            command: CommandId::new(),
        };
        input.id = OccurrenceId::new();
        input.task = Some(TaskId::new());
        change(&mut input);
        input
    };
    for input in [
        changed,
        reusing(&|input| input.task = created.task),
        reusing(&|input| input.id = created.id),
    ] {
        assert!(matches!(
            fixture.run_now(input),
            Err(StoreError::Command(crate::CommandErrorKind::Conflict(
                "a caller-supplied routine run identifier is already in use"
            )))
        ));
    }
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

    let mut missing_scheduled_task = scheduled_input(&fixture, fixture.due(), Timestamp::now());
    missing_scheduled_task.occurrence.as_mut().unwrap().task = None;
    assert!(matches!(
        fixture.admit_scheduled(missing_scheduled_task),
        Err(StoreError::Routine(crate::RoutineErrorKind::Invalid))
    ));
}

#[test]
fn run_now_rolls_back_every_write_when_occurrence_insert_fails() {
    let fixture = fixture();
    sql(
        &fixture.store,
        "CREATE TRIGGER fail_run_now_occurrence
         BEFORE INSERT ON routine_occurrences
         BEGIN SELECT RAISE(ABORT,'injected occurrence insert failure'); END;",
        [],
    );

    assert!(fixture.run_now(fixture.input.clone()).is_err());
    for (table, column, id) in [
        ("tasks", "id", fixture.input.task.unwrap().to_string()),
        (
            "pending_messages",
            "task_id",
            fixture.input.task.unwrap().to_string(),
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
    sql(&fixture.store, "DROP TRIGGER fail_run_now_occurrence", []);
    assert_eq!(
        fixture.run_now(fixture.input.clone()).unwrap(),
        fixture.input
    );
}

#[test]
fn an_interval_consumes_one_admission_once_across_restart() {
    let fixture = fixture();
    let first = fixture.due().resolved_at.unwrap();
    let due = |at| NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff {
            routine: fixture.input.routine,
            revision: RoutineRevision::new(2).unwrap(),
            at,
        },
        resolved_at: Some(at),
    };
    fixture.edit(|definition| {
        definition.recurrence = Recurrence::Interval {
            first,
            minutes: 120,
            limit: hull_core::IntervalLimit::Runs(1),
        };
        definition.next_due = Some(due(first));
    });
    let mut command = scheduled_input(&fixture, fixture.due(), Timestamp::now());
    command.occurrence.as_mut().unwrap().routine_revision = RoutineRevision::new(2).unwrap();
    command.following_due = Some(due(Timestamp::from_utc(
        first
            .as_utc()
            .checked_add(jiff::SignedDuration::from_hours(2))
            .unwrap(),
    )
    .unwrap()));
    let mut manual = fixture.input.clone();
    manual.routine_revision = RoutineRevision::new(2).unwrap();
    assert!(fixture.admit_scheduled(command.clone()).unwrap().is_some());
    assert!(fixture.run_now(manual).is_err());
    drop(fixture.store);
    let store = Store::open(&fixture.database).unwrap();
    assert!(
        store
            .admit_scheduled_occurrence(command, fixture.project)
            .is_err()
    );
    let item = listed(&store, fixture.project);
    assert_eq!(item.definition.runs_started, 1);
    assert!(!item.definition.enabled);
    assert!(item.definition.next_due.is_none());
    let mut extended = item.definition;
    let revision = extended.revision;
    extended.revision = revision.next().unwrap();
    extended.recurrence = Recurrence::Interval {
        first,
        minutes: 120,
        limit: hull_core::IntervalLimit::Runs(2),
    };
    let at = extended
        .recurrence
        .interval_slot(Timestamp::now(), 1)
        .unwrap();
    extended.next_due = Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff {
            routine: extended.id,
            revision: extended.revision,
            at,
        },
        resolved_at: Some(at),
    });
    store
        .edit_routine(EditRoutineInput {
            routine: extended.id,
            expected_revision: revision,
            expected_due: None,
            scheduled_at: Timestamp::now(),
            definition: extended,
        })
        .unwrap();
    let extended = listed(&store, fixture.project);
    assert!(extended.definition.enabled);
    assert!(extended.run_now_busy);
    let mut manual = fixture.input.clone();
    manual.routine_revision = extended.definition.revision;
    assert!(matches!(
        store.run_routine_now(manual, fixture.project),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(_)))
    ));
    assert_eq!(
        persisted_count(
            &store,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string()
        ),
        1
    );
}

#[test]
fn upgrading_a_copy_of_a_pre_interval_database_preserves_one_offs() {
    let fixture = fixture();
    let before = fixture.item().definition;
    drop(fixture.store);
    let copy = fixture.database.with_file_name("copy.sqlite");
    std::fs::copy(&fixture.database, &copy).unwrap();
    let connection = rusqlite::Connection::open(&copy).unwrap();
    connection.execute_batch("UPDATE routines SET definition_json=json_remove(definition_json,'$.runs_started'); PRAGMA user_version=145;").unwrap();
    drop(connection);
    let upgraded = Store::open(&copy).unwrap();
    assert_eq!(listed(&upgraded, fixture.project).definition, before);
}

#[test]
fn routine_edit_cannot_restore_a_skipped_slot_or_undo_a_pause() {
    for pause in [true, false] {
        let fixture = fixture();
        let first = fixture.due().resolved_at.unwrap();
        fixture.edit(|definition| {
            definition.recurrence = Recurrence::Interval {
                first,
                minutes: 120,
                limit: hull_core::IntervalLimit::Runs(4),
            };
            definition.next_due = Some(NextDue {
                nominal: NominalScheduledOccurrenceKey::OneOff {
                    routine: definition.id,
                    revision: definition.revision,
                    at: first,
                },
                resolved_at: Some(first),
            });
        });
        let mut definition = fixture.item().definition;
        let expected_due = fixture.due();
        let routine = definition.id;
        let expected_revision = definition.revision;
        if pause {
            fixture
                .store
                .set_routine_paused(SetRoutinePausedInput {
                    routine,
                    paused: true,
                    paused_at: Timestamp::now(),
                })
                .unwrap();
        } else {
            let at = Timestamp::from_utc(
                first
                    .as_utc()
                    .checked_add(jiff::SignedDuration::from_hours(2))
                    .unwrap(),
            )
            .unwrap();
            fixture
                .admit_scheduled(AdmitScheduledOccurrenceInput {
                    expected_due: expected_due.clone(),
                    following_due: Some(NextDue {
                        nominal: NominalScheduledOccurrenceKey::OneOff {
                            routine,
                            revision: expected_revision,
                            at,
                        },
                        resolved_at: Some(at),
                    }),
                    occurrence: None,
                })
                .unwrap();
        }
        definition.revision = expected_revision.next().unwrap();
        definition.next_due = Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision: definition.revision,
                at: first,
            },
            resolved_at: Some(first),
        });
        assert!(matches!(
            fixture.store.edit_routine(EditRoutineInput {
                routine,
                expected_revision,
                expected_due: Some(expected_due),
                scheduled_at: Timestamp::now(),
                definition
            }),
            Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict
            ))
        ));
    }
}

#[test]
fn skipping_the_final_interval_and_renaming_does_not_reopen_it() {
    let fixture = fixture();
    let first = fixture.due().resolved_at.unwrap();
    fixture.edit(|definition| {
        definition.recurrence = Recurrence::Interval {
            first,
            minutes: 120,
            limit: hull_core::IntervalLimit::Until(first),
        };
        definition.next_due = Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine: definition.id,
                revision: definition.revision,
                at: first,
            },
            resolved_at: Some(first),
        });
    });
    let mut due = fixture.due();
    fixture
        .admit_scheduled(AdmitScheduledOccurrenceInput {
            expected_due: due.clone(),
            following_due: None,
            occurrence: None,
        })
        .unwrap();
    let mut definition = fixture.item().definition;
    let expected_revision = definition.revision;
    definition.revision = expected_revision.next().unwrap();
    definition.work.outcome = "Renamed".into();
    if let NominalScheduledOccurrenceKey::OneOff { revision, .. } = &mut due.nominal {
        *revision = definition.revision;
    }
    definition.next_due = Some(due);
    fixture
        .store
        .edit_routine(EditRoutineInput {
            routine: definition.id,
            expected_revision,
            expected_due: None,
            scheduled_at: first,
            definition,
        })
        .unwrap();
    drop(fixture.store);
    let saved = listed(&Store::open(&fixture.database).unwrap(), fixture.project);
    assert!(!saved.definition.enabled && saved.definition.next_due.is_none());
}

#[test]
fn schema_146_keeps_interval_progress_and_unlimited_calendar_slots() {
    let fixture = fixture();
    let first = fixture.due().resolved_at.unwrap();
    let routine = fixture.input.routine;
    let project = fixture.project;
    let calendar = RoutineId::new();
    let mut daily = fixture.item().definition;
    daily.id = calendar;
    daily.recurrence = Recurrence::Daily {
        at_local: jiff::civil::time(9, 0, 0, 0),
        zone: hull_core::ValidatedZone::parse("UTC").unwrap(),
        repeat: Default::default(),
    };
    daily.next_due = Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::Recurring {
            routine: calendar,
            revision: RoutineRevision::FIRST,
            local: jiff::civil::date(2027, 1, 1).at(9, 0, 0, 0),
            zone_name: "UTC".into(),
        },
        resolved_at: Timestamp::from_utc("2027-01-01T09:00:00Z".parse().unwrap()),
    });
    fixture
        .store
        .create_routine(CreateRoutineInput {
            definition: daily.clone(),
            scheduled_at: first,
        })
        .unwrap();
    drop(fixture.store);
    let connection = rusqlite::Connection::open(&fixture.database).unwrap();
    let interval = serde_json::json!({"kind":"interval","schedule":{"first":first,"hours":2,"limit":{"runs":8}}});
    connection.execute("UPDATE routines SET definition_json=json_set(definition_json,'$.recurrence',json(?1),'$.runs_started',3) WHERE routine_id=?2",params![interval.to_string(),routine.to_string()]).unwrap();
    connection.execute_batch("UPDATE routines SET definition_json=json_remove(definition_json,'$.recurrence.schedule.repeat'); PRAGMA user_version=146;").unwrap();
    drop(connection);
    let store = Store::open(&fixture.database).unwrap();
    let interval = store.routine(project, routine).unwrap().unwrap().definition;
    assert_eq!(interval.runs_started, 3);
    assert_eq!(
        interval.recurrence,
        Recurrence::Interval {
            first,
            minutes: 120,
            limit: hull_core::IntervalLimit::Runs(8)
        }
    );
    let upgraded = store
        .routine(project, calendar)
        .unwrap()
        .unwrap()
        .definition;
    assert_eq!(upgraded.next_due, daily.next_due);
    assert_eq!(
        upgraded.recurrence.calendar().unwrap(),
        hull_core::CalendarRepeat {
            anchor: jiff::civil::date(2027, 1, 1),
            ..Default::default()
        }
    );
}

#[test]
fn final_calendar_deadline_can_be_admitted_or_skipped_once() {
    for skip in [false, true] {
        let fixture = fixture();
        let routine = fixture.input.routine;
        let at = Timestamp::from_utc("2025-01-06T09:00:00Z".parse().unwrap()).unwrap();
        let revision = RoutineRevision::new(2).unwrap();
        let date = jiff::civil::date(2025, 1, 6);
        fixture.edit(|d| {
            d.recurrence = Recurrence::Weekly {
                weekdays: vec![jiff::civil::Weekday::Monday],
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: hull_core::ValidatedZone::parse("UTC").unwrap(),
                repeat: hull_core::CalendarRepeat {
                    anchor: date,
                    every: 2,
                    limit: hull_core::IntervalLimit::Until(at),
                },
            };
            d.next_due = Some(NextDue {
                nominal: NominalScheduledOccurrenceKey::Recurring {
                    routine,
                    revision,
                    local: date.at(9, 0, 0, 0),
                    zone_name: "UTC".into(),
                },
                resolved_at: Some(at),
            });
        });
        let mut input = scheduled_input(&fixture, fixture.due(), at);
        if skip {
            input.occurrence = None;
        } else {
            input.occurrence.as_mut().unwrap().routine_revision = revision;
        }
        assert_eq!(
            fixture.admit_scheduled(input.clone()).unwrap().is_some(),
            !skip
        );
        assert!(fixture.admit_scheduled(input).is_err());
        drop(fixture.store);
        let reopened = Store::open(&fixture.database).unwrap();
        let d = reopened
            .routine(fixture.project, routine)
            .unwrap()
            .unwrap()
            .definition;

        assert!(!d.enabled && d.next_due.is_none());
        assert_eq!(d.runs_started, u32::from(!skip));
        let mut once = d;
        let later = Timestamp::from_utc("2099-02-01T00:00:00Z".parse().unwrap()).unwrap();
        once.recurrence = Recurrence::OneOff { at: later };
        once.revision = revision.next().unwrap();
        once.next_due = Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision: once.revision,
                at: later,
            },
            resolved_at: Some(later),
        });
        reopened
            .edit_routine(EditRoutineInput {
                routine,
                expected_due: None,
                expected_revision: revision,
                scheduled_at: Timestamp::now(),
                definition: once,
            })
            .unwrap();
        assert!(
            reopened
                .routine(fixture.project, routine)
                .unwrap()
                .unwrap()
                .definition
                .enabled
        );
    }
}

#[test]
fn impossible_month_phase_cannot_create_or_disable_a_routine() {
    let fixture = fixture();
    let saved = fixture.item().definition;
    let mut definition = saved.clone();
    definition.recurrence = Recurrence::Monthly {
        repeat: hull_core::CalendarRepeat {
            anchor: jiff::civil::date(2027, 2, 1),
            every: 12,
            limit: hull_core::IntervalLimit::Never,
        },
        day_of_month: 31,
        at_local: jiff::civil::time(9, 0, 0, 0),
        zone: hull_core::ValidatedZone::parse("UTC").unwrap(),
    };
    let scheduled_at = Timestamp::now();
    definition.next_due = None;
    definition.id = RoutineId::new();
    assert!(!definition.recurrence.has_matching_date());
    assert!(
        fixture
            .store
            .create_routine(CreateRoutineInput {
                definition: definition.clone(),
                scheduled_at
            })
            .is_err()
    );
    definition.id = saved.id;
    definition.revision = saved.revision.next().unwrap();
    assert!(
        fixture
            .store
            .edit_routine(EditRoutineInput {
                routine: saved.id,
                expected_revision: saved.revision,
                expected_due: saved.next_due.clone(),
                scheduled_at,
                definition
            })
            .is_err()
    );
    assert_eq!(fixture.item().definition, saved);
}
