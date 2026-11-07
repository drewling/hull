use super::*;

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
        .transition_run(CommandId::new(), run, RunState::Interrupted, fence)
        .unwrap();
    let scheduled = scheduled_input(
        &fixture,
        routine.definition.next_due.unwrap(),
        Timestamp::now(),
    );

    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let replay = reopened
        .run_routine_now(fixture.input.clone(), fixture.project)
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
        .admit_scheduled_occurrence(scheduled, fixture.project)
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
        .transition_run(CommandId::new(), run, RunState::Uncertain, fence)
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
            .transition_run(CommandId::new(), run, run_state, fence)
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
        .acquire_owner(project, seat, "routine-test", expiry)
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
}
