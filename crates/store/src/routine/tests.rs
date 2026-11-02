use super::*;
use crate::RecoveryStart;
use hull_core::{
    ArtifactRef, CommandId, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    Occurrence, OccurrenceId, OccurrenceKey, OccurrenceTiming, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, Recurrence, RoutineDefinition, RoutineRevision, Scope,
    SeatId, SourceRevision, TaskId, WakeId,
};
use std::path::PathBuf;

struct Fixture {
    _directory: tempfile::TempDir,
    database: PathBuf,
    store: Store,
    operation: super::super::ProjectOperationPermit,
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
    let operation = store.begin_project_operation(project).unwrap();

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
        operation,
        payload,
        input,
    }
}

impl Fixture {
    fn run_now(&self, input: RunRoutineNowInput) -> Result<RunRoutineNowOutcome, StoreError> {
        self.store.run_routine_now(input, &self.operation.as_ref())
    }

    fn admit_scheduled(
        &self,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<AdmitScheduledOccurrenceOutcome, StoreError> {
        self.store
            .admit_scheduled_occurrence(input, &self.operation.as_ref())
    }
}

fn operation_after_recovery(
    store: &Store,
    project: ProjectId,
) -> super::super::ProjectOperationPermit {
    if let RecoveryStart::Lease(recovery) = store.begin_project_recovery(project).unwrap() {
        recovery.finish(store).unwrap();
    }
    store.begin_project_operation(project).unwrap()
}

fn start_routine_run(fixture: &Fixture, holder: &str) -> (RunRoutineNowOutcome, RunId, OwnerFence) {
    let outcome = fixture.run_now(fixture.input.clone()).unwrap();
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1;
    fixture
        .store
        .mark_wake_delivered(
            outcome.occurrence.wake.unwrap(),
            &fixture.operation.as_ref(),
        )
        .unwrap();
    let expires_at = Timestamp::from_utc(Timestamp::now().as_utc() + chrono::Duration::minutes(5));
    let owner = fixture
        .store
        .acquire_owner(
            routine.definition.target,
            holder,
            expires_at,
            &fixture.operation.as_ref(),
        )
        .unwrap();
    let run = RunId::new();
    fixture
        .store
        .begin_run(
            CommandId::new(),
            hull_core::RunContext::new(
                run,
                outcome.receipt.task.unwrap(),
                routine.definition.scope,
                owner.fence,
                Vec::new(),
            ),
            &fixture.operation.as_ref(),
        )
        .unwrap();
    (outcome, run, owner.fence)
}

#[test]
fn seat_created_routines_require_the_current_owner_and_replay_safely() {
    let fixture = fixture();
    let (_, run, fence) = start_routine_run(&fixture, "own-routine-create");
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
    let created = fixture
        .store
        .create_routine_for_seat(input.clone(), run, fence)
        .unwrap();
    drop(fixture.operation);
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
        reopened.create_routine_for_seat(input, run, fence).unwrap(),
        created
    );
    assert!(
        reopened
            .events_after(project, hull_core::EventCursor::ZERO, 10_000)
            .unwrap()
            .events
            .iter()
            .any(|event| event.actor == Actor::Seat(fence.seat)
                && matches!(
                    &event.event,
                    DomainEvent::RoutineCreated { definition } if definition.id == routine
                ))
    );

    let other_seat = SeatId::new();
    reopened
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
        reopened.create_routine_for_seat(
            CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: foreign_definition,
            },
            run,
            fence,
        ),
        Err(StoreError::WrongOwner)
    ));

    advance_owner_generation(&reopened, fence.seat);
    assert!(matches!(
        reopened.create_routine_for_seat(
            CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition,
            },
            run,
            fence,
        ),
        Err(StoreError::StaleFence)
    ));
}

fn advance_owner_generation(store: &Store, seat: SeatId) {
    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "UPDATE owner_leases SET generation=generation+1 WHERE seat_id=?1",
                [seat.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
        .unwrap();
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

#[test]
fn schema_upgrade_preserves_occurrence_history_and_accepts_run_lifecycle_states() {
    let mut connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY);
             CREATE TABLE routines(
                 project_id TEXT NOT NULL,
                 routine_id TEXT NOT NULL,
                 PRIMARY KEY(project_id,routine_id)
             );
             CREATE TABLE routine_occurrences(
                 project_id TEXT NOT NULL,
                 occurrence_id TEXT NOT NULL UNIQUE,
                 routine_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 occurrence_key_json TEXT NOT NULL,
                 disposition TEXT NOT NULL CHECK(disposition IN ('pending','held','skipped','coalesced','enqueued','delivered','running','completed','failed')),
                 command_id TEXT NOT NULL UNIQUE,
                 occurrence_json TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,occurrence_id),
                 UNIQUE(project_id,occurrence_key_json),
                 FOREIGN KEY(project_id,routine_id) REFERENCES routines(project_id,routine_id)
             );
             CREATE INDEX routine_occurrences_by_routine_created
                 ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
             INSERT INTO projects VALUES('project');
             INSERT INTO routines VALUES('project','routine');
             INSERT INTO routine_occurrences VALUES(
                 'project','old-occurrence','routine',1,'old-key','completed',
                 'old-command','{}','2026-10-24T00:00:00Z'
             );
             PRAGMA user_version=21;",
        )
        .unwrap();

    migrate(&mut connection).unwrap();

    let version = connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .unwrap();
    assert_eq!(version, 22);
    let retained: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM routine_occurrences WHERE occurrence_id='old-occurrence' AND disposition='completed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, 1);
    connection
        .execute(
            "INSERT INTO routine_occurrences VALUES(
                'project','interrupted-occurrence','routine',1,'interrupted-key','interrupted',
                'interrupted-command','{}','2026-10-24T00:00:00Z'
            )",
            [],
        )
        .unwrap();
    let indexed_links: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index'
             AND name IN ('routine_occurrences_by_task','routine_occurrences_by_wake','routine_occurrences_by_run')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed_links, 3);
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
fn lead_routine_retry_hash_ignores_clock_derived_schedule_projection() {
    let fixture = fixture();
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1
        .definition;
    let original = CreateRoutineInput {
        command_id: CommandId::new(),
        scheduled_at: Timestamp::now(),
        definition: routine,
    };
    let mut retried = original.clone();
    retried.scheduled_at =
        Timestamp::from_utc(retried.scheduled_at.as_utc() + chrono::Duration::minutes(1));
    retried.definition.next_due = None;

    assert_eq!(
        create_routine_payload_hash(&original, true).unwrap(),
        create_routine_payload_hash(&retried, true).unwrap()
    );
    assert_ne!(
        create_routine_payload_hash(&original, false).unwrap(),
        create_routine_payload_hash(&retried, false).unwrap()
    );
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
    drop(fixture.operation);
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let deleted = reopened.routine(project, routine).unwrap().unwrap();
    assert!(deleted.deleted_at.is_some());
    assert_eq!(deleted.definition.revision, revision.revision);
}

#[test]
fn own_routine_deletion_is_seat_scoped_and_replayable() {
    let fixture = fixture();
    let (_, run, fence) = start_routine_run(&fixture, "routine-delete-test");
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
            fence,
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
        fence,
        routine,
        expected_revision,
    };
    let original = fixture.store.delete_own_routine(input.clone()).unwrap();
    advance_owner_generation(&fixture.store, fence.seat);
    let replayed = fixture.store.delete_own_routine(input).unwrap();
    assert_eq!(replayed, original);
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
fn own_routine_deletion_rejects_a_stale_run_owner_fence() {
    let fixture = fixture();
    let (_, run, fence) = start_routine_run(&fixture, "routine-delete-stale-test");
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
        fence,
        routine: item.definition.id,
        expected_revision: item.definition.revision,
    };

    advance_owner_generation(&fixture.store, fence.seat);

    assert!(matches!(
        fixture.store.delete_own_routine(input),
        Err(StoreError::StaleFence)
    ));
    assert!(
        fixture
            .store
            .routine(project, item.definition.id)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_none()
    );
}

#[test]
fn scheduled_nominal_key_creates_one_atomic_run_and_replays_after_due_advances() {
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
    let scheduled_at = Timestamp::now();
    let command_id = CommandId::new();
    let occurrence = Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::Scheduled(due.nominal.clone()),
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
    };
    let input = AdmitScheduledOccurrenceInput {
        command_id,
        routine: fixture.input.routine,
        expected_revision: RoutineRevision::FIRST,
        expected_due: due,
        following_due: None,
        scheduled_at,
        occurrence,
        history: Vec::new(),
    };

    let committed = fixture.admit_scheduled(input.clone()).unwrap();
    assert!(committed.newly_created);
    assert_eq!(committed.receipt.task, input.occurrence.task);
    assert_eq!(
        fixture
            .store
            .routine_with_project(input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due,
        None
    );

    let exact_retry = fixture.admit_scheduled(input.clone()).unwrap();
    assert!(!exact_retry.newly_created);
    assert_eq!(exact_retry.occurrence, committed.occurrence);
    assert_eq!(exact_retry.receipt, committed.receipt);

    let mut competing = input.clone();
    competing.command_id = CommandId::new();
    competing.occurrence.id = OccurrenceId::new();
    competing.occurrence.task = Some(TaskId::new());
    competing.occurrence.obligation = Some(QueueItemId::new());
    competing.occurrence.wake = Some(WakeId::new());
    let replay = fixture.admit_scheduled(competing).unwrap();
    assert!(!replay.newly_created);
    assert_eq!(replay.command_id, command_id);
    assert_eq!(replay.occurrence, committed.occurrence);
    assert_eq!(
        persisted_count(
            &fixture.store,
            "routine_occurrences",
            "routine_id",
            &input.routine.to_string(),
        ),
        1
    );
}

#[test]
fn scheduled_overlap_is_held_without_creating_a_second_task_or_wake() {
    let fixture = fixture();
    let active = fixture.run_now(fixture.input.clone()).unwrap();
    let due = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1
        .definition
        .next_due
        .unwrap();
    let scheduled_at = Timestamp::now();
    let input = AdmitScheduledOccurrenceInput {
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
    };

    let held = fixture.admit_scheduled(input).unwrap();
    assert_eq!(
        held.occurrence.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::ActiveOccurrence,
        }
    );
    assert!(held.occurrence.task.is_none());
    assert!(held.occurrence.obligation.is_none());
    assert!(held.occurrence.wake.is_none());
    assert_eq!(held.receipt.task, None);
    assert_eq!(
        persisted_count(
            &fixture.store,
            "tasks",
            "id",
            &active.occurrence.task.unwrap().to_string(),
        ),
        1
    );
    assert_eq!(
        persisted_count(
            &fixture.store,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        2
    );
}

#[test]
fn interrupted_routine_run_survives_reopen_and_keeps_the_next_occurrence_held() {
    let fixture = fixture();
    let (run_now, run, fence) = start_routine_run(&fixture, "routine-lifecycle-test");
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1;
    let task = run_now.receipt.task.unwrap();
    fixture
        .store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Interrupted,
            fence,
            &fixture.operation.as_ref(),
        )
        .unwrap();
    let scheduled = scheduled_input(
        &fixture,
        routine.definition.next_due.unwrap(),
        Timestamp::now(),
    );

    drop(fixture.operation);
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let project = reopened
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .0;
    let operation = operation_after_recovery(&reopened, project);
    let replay = reopened
        .run_routine_now(fixture.input.clone(), &operation.as_ref())
        .unwrap();
    assert!(!replay.newly_created);
    assert_eq!(replay.occurrence.run, Some(run));
    assert_eq!(
        replay.occurrence.disposition,
        OccurrenceDisposition::Interrupted
    );
    assert!(replay.occurrence.delivered_at.is_some());
    assert!(replay.occurrence.started_at.is_some());
    assert!(replay.occurrence.finished_at.is_none());

    let held = reopened
        .admit_scheduled_occurrence(scheduled, &operation.as_ref())
        .unwrap();
    assert_eq!(
        held.occurrence.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::ActiveOccurrence,
        }
    );
    assert!(held.occurrence.task.is_none());
    assert!(held.occurrence.wake.is_none());
    assert_eq!(
        persisted_count(&reopened, "tasks", "id", &task.to_string()),
        1
    );
    assert_eq!(
        persisted_count(
            &reopened,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        2
    );
}

#[test]
fn uncertain_effect_run_remains_blocking_after_its_run_state_changes() {
    let fixture = fixture();
    let (run_now, run, fence) = start_routine_run(&fixture, "uncertain-routine-test");
    fixture
        .store
        .transition_run(
            CommandId::new(),
            run,
            RunState::Uncertain,
            fence,
            &fixture.operation.as_ref(),
        )
        .unwrap();

    let replay = fixture.run_now(fixture.input.clone()).unwrap();
    assert!(!replay.newly_created);
    assert_eq!(replay.occurrence.run, Some(run));
    assert_eq!(
        replay.occurrence.disposition,
        OccurrenceDisposition::Failed {
            reason: OccurrenceFailureReason::EffectUncertain,
        }
    );
    assert!(replay.occurrence.finished_at.is_some());
    let project = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        fixture.store.list_routines(project, 0, 1).unwrap().routines[0].last_run,
        Some(RoutineLastRun {
            project,
            routine: fixture.input.routine,
            occurrence: replay.occurrence.id,
            task: replay.occurrence.task.unwrap(),
            obligation: replay.occurrence.obligation.unwrap(),
            run,
            state: RoutineLastRunState::Uncertain,
            at: replay.occurrence.finished_at.unwrap(),
        })
    );

    let due = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1
        .definition
        .next_due
        .unwrap();
    let held = fixture
        .admit_scheduled(scheduled_input(&fixture, due, Timestamp::now()))
        .unwrap();
    assert_eq!(
        held.occurrence.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::ActiveOccurrence,
        }
    );
    assert_eq!(
        persisted_count(
            &fixture.store,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        2
    );
    assert_eq!(run_now.occurrence.run, None);
}

#[test]
fn completed_and_cancelled_runs_keep_distinct_occurrence_outcomes() {
    for (run_state, expected) in [
        (RunState::Completed, OccurrenceDisposition::Completed),
        (RunState::Cancelled, OccurrenceDisposition::Cancelled),
    ] {
        let fixture = fixture();
        let project = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .0;
        let (_, run, fence) = start_routine_run(&fixture, "terminal-routine-test");
        fixture
            .store
            .transition_run(
                CommandId::new(),
                run,
                run_state,
                fence,
                &fixture.operation.as_ref(),
            )
            .unwrap();
        let replay = fixture.run_now(fixture.input.clone()).unwrap();
        assert_eq!(replay.occurrence.run, Some(run));
        assert_eq!(replay.occurrence.disposition, expected);
        let listed = fixture.store.list_routines(project, 0, 1).unwrap();
        assert_eq!(
            listed.routines[0].last_run,
            Some(RoutineLastRun {
                project,
                routine: fixture.input.routine,
                occurrence: replay.occurrence.id,
                task: replay.occurrence.task.unwrap(),
                obligation: replay.occurrence.obligation.unwrap(),
                run,
                state: if run_state == RunState::Completed {
                    RoutineLastRunState::Ok
                } else {
                    RoutineLastRunState::Failed
                },
                at: replay.occurrence.finished_at.unwrap(),
            })
        );
        assert!(replay.occurrence.finished_at.is_some());
    }
}

#[test]
fn scheduled_work_stays_linked_but_undeliverable_under_human_control() {
    let fixture = fixture();
    let (project, item) = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap();
    let seat = item.definition.target;
    let now = Timestamp::now();
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5));
    let owner = fixture
        .store
        .acquire_owner(seat, "routine-test", expiry, &fixture.operation.as_ref())
        .unwrap();
    fixture
        .store
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(crate::HumanControlLease {
                project,
                seat,
                generation: owner.fence.generation,
                control_revision: 1,
                expires_at: expiry,
            }),
            &fixture.operation.as_ref(),
        )
        .unwrap();

    let due = item.definition.next_due.unwrap();
    let occurrence = Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::Scheduled(due.nominal.clone()),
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
        created_at: now,
        delivered_at: None,
        started_at: None,
        finished_at: None,
        result: None,
    };
    let admitted = fixture
        .admit_scheduled(AdmitScheduledOccurrenceInput {
            command_id: CommandId::new(),
            routine: fixture.input.routine,
            expected_revision: RoutineRevision::FIRST,
            expected_due: due,
            following_due: None,
            scheduled_at: now,
            occurrence,
            history: Vec::new(),
        })
        .unwrap();

    assert_eq!(
        admitted.occurrence.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::HumanControl,
        }
    );
    let task = admitted.occurrence.task.unwrap();
    let wake = admitted.occurrence.wake.unwrap();
    assert_eq!(admitted.receipt.task, Some(task));
    assert_eq!(
        persisted_count(&fixture.store, "tasks", "id", &task.to_string()),
        1
    );
    assert_eq!(
        persisted_count(&fixture.store, "wake_intents", "id", &wake.to_string()),
        1
    );
    assert!(matches!(
        fixture.store.claim_wake(
            CommandId::new(),
            project,
            wake,
            "routine-test",
            now,
            expiry,
            &fixture.operation.as_ref(),
        ),
        Err(StoreError::HumanControlActive)
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // One integration test deliberately verifies the complete persisted graph and replay.
fn run_now_preserves_caller_ids_and_exact_replay_survives_reopen() {
    let fixture = fixture();
    let original = fixture.run_now(fixture.input.clone()).unwrap();
    assert!(original.newly_created);
    assert_eq!(
        fixture
            .store
            .routine_run_now_replay(&fixture.input)
            .unwrap(),
        Some(RunRoutineNowOutcome {
            newly_created: false,
            ..original.clone()
        })
    );
    assert_eq!(original.occurrence, fixture.input.occurrence);
    assert_eq!(original.receipt.task, fixture.input.occurrence.task);
    assert_eq!(
        original.receipt.queue_item,
        fixture.input.occurrence.obligation
    );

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

    drop(fixture.operation);
    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let project = reopened
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .0;
    let operation = operation_after_recovery(&reopened, project);
    let replayed = reopened
        .run_routine_now(fixture.input.clone(), &operation.as_ref())
        .unwrap();
    assert!(!replayed.newly_created);
    assert_eq!(replayed.receipt, original.receipt);
    assert_eq!(replayed.occurrence, original.occurrence);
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
fn run_now_rejects_changed_payload_and_preexisting_caller_ids() {
    let fixture = fixture();
    let created = fixture.run_now(fixture.input.clone()).unwrap();
    let mut changed = fixture.input.clone();
    changed.title.push('!');
    assert!(matches!(
        fixture.run_now(changed),
        Err(StoreError::CommandPayloadConflict)
    ));

    let mut task_collision = fixture.input.clone();
    task_collision.command_id = CommandId::new();
    task_collision.occurrence.key = OccurrenceKey::RunNow {
        command: task_collision.command_id,
    };
    task_collision.occurrence.id = OccurrenceId::new();
    task_collision.occurrence.task = created.occurrence.task;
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
    obligation_collision.occurrence.obligation = created.occurrence.obligation;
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
    wake_collision.occurrence.wake = created.occurrence.wake;
    assert!(matches!(
        fixture.run_now(wake_collision),
        Err(StoreError::RoutineRunIdentifierConflict)
    ));

    let mut occurrence_collision = fixture.input.clone();
    occurrence_collision.command_id = CommandId::new();
    occurrence_collision.occurrence.key = OccurrenceKey::RunNow {
        command: occurrence_collision.command_id,
    };
    occurrence_collision.occurrence.id = created.occurrence.id;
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
fn run_now_rolls_back_every_write_when_receipt_insert_fails() {
    let fixture = fixture();
    fixture
        .store
        .with_connection(|connection| {
            connection
                .execute_batch(
                    "CREATE TRIGGER fail_run_now_receipt
                     BEFORE INSERT ON receipts
                     BEGIN SELECT RAISE(ABORT,'injected receipt insert failure'); END;",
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
        (
            "receipts",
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
                .execute_batch("DROP TRIGGER fail_run_now_receipt;")
                .map_err(StoreError::from)
        })
        .unwrap();
    assert!(
        fixture
            .run_now(fixture.input.clone())
            .unwrap()
            .newly_created
    );
}
