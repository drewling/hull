use super::*;
use crate::{AcquireSeatControlInput, RequestSeatControlInput};

#[test]
fn scheduled_nominal_key_creates_one_atomic_run_and_returns_existing_occurrence() {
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
    assert_eq!(committed.task, input.occurrence.task);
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

    let same_nominal_key = fixture.admit_scheduled(input.clone()).unwrap();
    assert_eq!(same_nominal_key, committed);

    let mut competing = input.clone();
    competing.command_id = CommandId::new();
    competing.occurrence.id = OccurrenceId::new();
    competing.occurrence.task = Some(TaskId::new());
    competing.occurrence.obligation = Some(QueueItemId::new());
    competing.occurrence.wake = Some(WakeId::new());
    let competing_admission = fixture.admit_scheduled(competing).unwrap();
    assert_eq!(competing_admission, committed);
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
        held.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::ActiveOccurrence,
        }
    );
    assert!(held.task.is_none());
    assert!(held.obligation.is_none());
    assert!(held.wake.is_none());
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
        2
    );
}

#[test]
fn interrupted_routine_run_survives_reopen_and_keeps_the_next_occurrence_held() {
    let fixture = fixture();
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
        .transition_run(CommandId::new(), run, RunState::Interrupted, seat)
        .unwrap();
    let scheduled = scheduled_input(
        &fixture,
        routine.definition.next_due.unwrap(),
        Timestamp::now(),
    );

    drop(fixture.store);
    let reopened = Store::open(&fixture.database).unwrap();
    let stored_run_now = persisted_occurrence(&reopened, fixture.input.occurrence.id);
    assert_eq!(stored_run_now.run, Some(run));
    assert_eq!(
        stored_run_now.disposition,
        OccurrenceDisposition::Interrupted
    );
    assert!(stored_run_now.delivered_at.is_some());
    assert!(stored_run_now.started_at.is_some());
    assert!(stored_run_now.finished_at.is_none());

    let held = reopened
        .admit_scheduled_occurrence(scheduled, fixture.project)
        .unwrap();
    assert_eq!(
        held.disposition,
        OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::ActiveOccurrence,
        }
    );
    assert!(held.task.is_none());
    assert!(held.wake.is_none());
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
    let (run_now, run, seat) = start_routine_run(&fixture);
    fixture
        .store
        .transition_run(CommandId::new(), run, RunState::Uncertain, seat)
        .unwrap();

    let stored_run_now = persisted_occurrence(&fixture.store, fixture.input.occurrence.id);
    assert_eq!(stored_run_now.run, Some(run));
    assert_eq!(
        stored_run_now.disposition,
        OccurrenceDisposition::Failed {
            reason: OccurrenceFailureReason::EffectUncertain,
        }
    );
    assert!(stored_run_now.finished_at.is_some());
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
            occurrence: stored_run_now.id,
            task: stored_run_now.task.unwrap(),
            obligation: stored_run_now.obligation.unwrap(),
            run,
            state: RoutineLastRunState::Uncertain,
            at: stored_run_now.finished_at.unwrap(),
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
        held.disposition,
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
    assert_eq!(run_now.run, None);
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
            .transition_run(CommandId::new(), run, run_state, seat)
            .unwrap();
        let stored_run_now = persisted_occurrence(&fixture.store, fixture.input.occurrence.id);
        assert_eq!(stored_run_now.run, Some(run));
        assert_eq!(stored_run_now.disposition, expected);
        let listed = fixture.store.list_routines(project, 0, 1).unwrap();
        assert_eq!(
            listed.routines[0].last_run,
            Some(RoutineLastRun {
                project,
                routine: fixture.input.routine,
                occurrence: stored_run_now.id,
                task: stored_run_now.task.unwrap(),
                obligation: stored_run_now.obligation.unwrap(),
                run,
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
    fixture
        .store
        .set_human_control_lease(
            project,
            seat,
            0,
            Some(crate::HumanControlLease {
                project,
                seat,
                expected_control_revision: 0,
                actor: hull_core::Actor::User,
                holder,
            },
        )
        .unwrap();
    if acquire_control {
        let acquired = store
            .acquire_seat_control(
                CommandId::new(),
                AcquireSeatControlInput {
                    project,
                    seat,
                    request,
                    expected_control_revision: 1,
                    actor: hull_core::Actor::User,
                    holder,
                    runtime_quiescent: true,
                },
            )
            .unwrap();
        assert_eq!(acquired.outcome, hull_core::SeatControlOutcome::Acquired);
    }
}

#[test]
fn scheduled_work_stays_linked_and_held_under_pending_or_acquired_seat_control() {
    for acquire_control in [false, true] {
        let fixture = fixture();
        let (project, item) = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap();
        let seat = item.definition.target;
        request_control(&fixture.store, project, seat, acquire_control);

        let now = Timestamp::now();
        let due = item.definition.next_due.unwrap();
        let scheduled_for = due.resolved_at.unwrap();
        let nominal = due.nominal.clone();
        let task = TaskId::new();
        let obligation = QueueItemId::new();
        let wake = WakeId::new();
        let admitted = fixture
            .admit_scheduled(AdmitScheduledOccurrenceInput {
                command_id: CommandId::new(),
                routine: fixture.input.routine,
                expected_revision: RoutineRevision::FIRST,
                expected_due: due,
                following_due: None,
                scheduled_at: now,
                occurrence: Occurrence {
                    id: OccurrenceId::new(),
                    key: OccurrenceKey::Scheduled(nominal),
                    routine: fixture.input.routine,
                    routine_revision: RoutineRevision::FIRST,
                    timing: OccurrenceTiming::Scheduled {
                        resolution: hull_core::OccurrenceResolution::Resolved {
                            scheduled_for,
                            offset_seconds: 0,
                        },
                    },
                    disposition: OccurrenceDisposition::Pending,
                    task: Some(task),
                    obligation: Some(obligation),
                    wake: Some(wake),
                    run: None,
                    created_at: now,
                    delivered_at: None,
                    started_at: None,
                    finished_at: None,
                    result: None,
                },
                history: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            admitted.disposition,
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::HumanControl,
            }
        );
        assert_eq!(admitted.task, Some(task));
        assert_eq!(admitted.obligation, Some(obligation));
        assert_eq!(admitted.wake, Some(wake));
        assert_eq!(
            persisted_count(&fixture.store, "tasks", "id", &task.to_string()),
            1
        );
        assert_eq!(
            persisted_count(&fixture.store, "queue_items", "id", &obligation.to_string()),
            1
        );
        assert_eq!(
            persisted_count(&fixture.store, "wake_intents", "id", &wake.to_string()),
            1
        );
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
    }
}
