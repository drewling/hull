use super::*;

#[test]
fn scheduled_nominal_key_creates_only_one_atomic_run() {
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
        wake: Some(WakeId::new()),
        run: None,
        created_at: scheduled_at,
        started_at: None,
        finished_at: None,
        result: None,
    };
    let input = AdmitScheduledOccurrenceInput {
        expected_due: due,
        following_due: None,
        occurrence: Some(occurrence),
    };

    assert!(matches!(
        fixture
            .store
            .admit_scheduled_occurrence(input.clone(), ProjectId::new()),
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
    let mut stale = input.clone();
    let revision = RoutineRevision::FIRST.next().unwrap();
    let stale_occurrence = stale.occurrence.as_mut().unwrap();
    stale_occurrence.routine_revision = revision;
    if let OccurrenceKey::Scheduled(NominalScheduledOccurrenceKey::OneOff {
        revision: key_revision,
        ..
    }) = &mut stale_occurrence.key
    {
        *key_revision = revision;
    }
    if let NominalScheduledOccurrenceKey::OneOff {
        revision: key_revision,
        ..
    } = &mut stale.expected_due.nominal
    {
        *key_revision = revision;
    }
    assert!(matches!(
        fixture.admit_scheduled(stale),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));

    let committed = fixture.admit_scheduled(input.clone()).unwrap().unwrap();
    assert_eq!(committed.task, input.occurrence.as_ref().unwrap().task);
    assert_eq!(
        fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due,
        None
    );
    assert!(
        fixture
            .store
            .list_routines(fixture.project, 0, 1)
            .unwrap()
            .routines[0]
            .has_scheduled_occurrence
    );

    assert!(matches!(
        fixture.admit_scheduled(input.clone()),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));

    let mut competing = input.clone();
    let competing_occurrence = competing.occurrence.as_mut().unwrap();
    competing_occurrence.id = OccurrenceId::new();
    competing_occurrence.task = Some(TaskId::new());
    competing_occurrence.wake = Some(WakeId::new());
    assert!(matches!(
        fixture.admit_scheduled(competing),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));
    assert_eq!(
        persisted_count(
            &fixture.store,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        1
    );
}

#[test]
fn scheduled_overlap_advances_without_creating_a_second_task_or_wake() {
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
    };

    let held = fixture.admit_scheduled(input).unwrap();
    assert!(held.is_none());
    assert_eq!(
        persisted_count(
            &fixture.store,
            "tasks",
            "id",
            &active.task.unwrap().to_string(),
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
        1
    );
}

#[test]
fn interrupted_routine_run_survives_reopen_and_allows_the_next_time_to_start() {
    let fixture = fixture_with_report_requested(true);
    let (run_now, run, seat) = start_routine_run(&fixture);
    let routine = fixture
        .store
        .routine_with_project(fixture.input.routine)
        .unwrap()
        .unwrap()
        .1;
    let task = run_now.task.unwrap();
    fixture
        .store
        .finish_run(run, RunState::Interrupted, seat, None)
        .unwrap();
    let scheduled = scheduled_input(
        &fixture,
        routine.definition.next_due.unwrap(),
        Timestamp::now(),
    );

    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let stored_run_now = persisted_occurrence(&reopened, fixture.input.id);
    assert_eq!(stored_run_now.run, Some(run));
    assert_eq!(
        stored_run_now.disposition,
        OccurrenceDisposition::Interrupted
    );
    assert!(stored_run_now.started_at.is_some());
    assert!(stored_run_now.finished_at.is_none());
    let delivered = reopened
        .project_completed_work(
            Scope::of_project(fixture.project),
            0,
            &hull_core::ClearedResults::default(),
        )
        .unwrap();
    assert_eq!(delivered.items.len(), 1);
    assert_eq!(delivered.items[0].task, task);
    assert_eq!(
        delivered.items[0].result_preview.as_deref(),
        Some("The routine was interrupted before it completed.")
    );
    assert_eq!(
        persisted_count(
            &reopened,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        1
    );

    let admitted = reopened
        .admit_scheduled_occurrence(scheduled, fixture.project)
        .unwrap()
        .unwrap();
    assert_eq!(admitted.routine, fixture.input.routine);
    assert_ne!(admitted.task, Some(task));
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
    assert_eq!(
        reopened
            .list_routines(fixture.project, 0, 1)
            .unwrap()
            .routines[0]
            .last_run,
        Some(RoutineLastRun {
            project: fixture.project,
            routine: fixture.input.routine,
            occurrence: stored_run_now.id,
            seat,
            task,
            has_declared_result: true,
            state: RoutineLastRunState::Interrupted,
            at: stored_run_now.started_at.unwrap(),
        })
    );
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
        let (_, run, seat) = start_routine_run(&fixture);
        fixture
            .store
            .finish_run(run, run_state, seat, None)
            .unwrap();
        let stored_run_now = persisted_occurrence(&fixture.store, fixture.input.id);
        assert_eq!(stored_run_now.run, Some(run));
        assert_eq!(stored_run_now.disposition, expected);
        let listed = fixture.store.list_routines(project, 0, 1).unwrap();
        assert_eq!(
            listed.routines[0].last_run,
            Some(RoutineLastRun {
                project,
                routine: fixture.input.routine,
                occurrence: stored_run_now.id,
                seat,
                task: stored_run_now.task.unwrap(),
                has_declared_result: false,
                state: if run_state == RunState::Completed {
                    RoutineLastRunState::Ok
                } else {
                    RoutineLastRunState::Failed
                },
                at: stored_run_now.finished_at.unwrap(),
            })
        );
        assert!(stored_run_now.finished_at.is_some());
    }
}

#[test]
fn requested_routine_reports_failed_and_cancelled_runs() {
    for (run_state, expected_disposition, expected_result) in [
        (
            RunState::Failed,
            OccurrenceDisposition::Failed {
                reason: OccurrenceFailureReason::ExecutionFailed,
            },
            "The routine failed before it completed.",
        ),
        (
            RunState::Cancelled,
            OccurrenceDisposition::Cancelled,
            "The routine was cancelled before it completed.",
        ),
    ] {
        let fixture = fixture_with_report_requested(true);
        let (occurrence, run, seat) = start_routine_run(&fixture);
        fixture
            .store
            .finish_run(run, run_state, seat, Some("provider diagnostic"))
            .unwrap();

        let delivered = fixture
            .store
            .project_completed_work(
                Scope::of_project(fixture.project),
                0,
                &hull_core::ClearedResults::default(),
            )
            .unwrap();
        assert_eq!(delivered.items.len(), 1);
        assert_eq!(delivered.items[0].task, occurrence.task.unwrap());
        assert_eq!(
            delivered.items[0].result_preview.as_deref(),
            Some(expected_result)
        );
        assert_eq!(
            persisted_occurrence(&fixture.store, fixture.input.id).disposition,
            expected_disposition
        );
    }

    // A run that already declared its outcome keeps it when it fails afterwards.
    let fixture = fixture_with_report_requested(true);
    let (occurrence, run, seat) = start_routine_run(&fixture);
    fixture
        .store
        .declare_work_cancelled(
            occurrence.task.unwrap(),
            run,
            hull_core::AttemptId::FIRST,
            seat,
            "No longer needed.".into(),
            Vec::new(),
        )
        .unwrap();
    fixture
        .store
        .finish_run(run, RunState::Failed, seat, Some("provider diagnostic"))
        .unwrap();
}

#[test]
fn schedule_only_routine_terminal_runs_and_reschedules_do_not_deliver() {
    let fixture = fixture();
    let (_, run, seat) = start_routine_run(&fixture);
    fixture
        .store
        .finish_run(run, RunState::Failed, seat, Some("provider diagnostic"))
        .unwrap();
    assert!(
        fixture
            .store
            .project_completed_work(
                Scope::of_project(fixture.project),
                0,
                &hull_core::ClearedResults::default(),
            )
            .unwrap()
            .items
            .is_empty()
    );

    let rescheduled = fixture_with_report_requested(true);
    let mut definition = rescheduled
        .store
        .routine(rescheduled.project, rescheduled.input.routine)
        .unwrap()
        .unwrap()
        .definition;
    definition.revision = RoutineRevision::new(2).unwrap();
    definition.next_due = None;
    rescheduled
        .store
        .edit_routine(EditRoutineInput {
            routine: rescheduled.input.routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition,
        })
        .unwrap();
    assert!(
        rescheduled
            .store
            .project_completed_work(
                Scope::of_project(rescheduled.project),
                0,
                &hull_core::ClearedResults::default(),
            )
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn a_due_time_that_does_not_run_advances_the_schedule_without_a_record() {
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
    let mut input = scheduled_input(&fixture, due, Timestamp::now());
    input.occurrence = None;

    assert!(fixture.admit_scheduled(input.clone()).unwrap().is_none());
    assert_eq!(
        fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due,
        None
    );
    assert_eq!(
        persisted_count(
            &fixture.store,
            "routine_occurrences",
            "routine_id",
            &fixture.input.routine.to_string(),
        ),
        0
    );
    assert!(matches!(
        fixture.admit_scheduled(input),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));
}
