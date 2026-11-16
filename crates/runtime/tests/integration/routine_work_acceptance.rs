use hull_core::PendingWorkObligations;
use hull_core::{
    CommandId, MissedRunPolicy, Occurrence, OccurrenceDisposition, OccurrenceId, OccurrenceKey,
    OccurrenceTiming, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Scope, SeatId, TaskId, Timestamp, WakeId,
};
use hull_core::{CreateRoutineInput, RunRoutineNowInput};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn routine_task_identity_and_wake_remain_admitted_through_runtime_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let database = directory.path().join("hull.sqlite3");
    let artifact_root = directory.path().join("artifacts");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(&database)?,
        artifact_root.clone(),
        vec![],
        vec![],
    )?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let (task, wake) = admit_routine_task(&runtime, project, seat).await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);

    let reopened = Runtime::new(Store::open(&database)?, artifact_root, vec![], vec![])?;
    assert_reopened_task(&reopened, project, seat, task, wake).await?;
    reopened.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn one_off_catch_up_includes_exactly_24_hours_but_skips_older_work()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3"))?,
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let now = Timestamp::from_utc("2024-05-02T12:00:00Z".parse()?).unwrap();
    let exact = Timestamp::from_utc("2024-05-01T12:00:00Z".parse()?).unwrap();
    let older = Timestamp::from_utc("2024-05-01T11:59:59Z".parse()?).unwrap();
    let exact_routine = create_one_off(&runtime, project, seat, exact).await?;
    let older_routine = create_one_off(&runtime, project, seat, older).await?;

    let exact_candidate = runtime
        .prepare_scheduled_occurrence(project, exact_routine, now)
        .await?
        .expect("exactly 24 hours late is due");
    let admitted = runtime
        .admit_scheduled_occurrence(project, exact_candidate)
        .await?;
    assert_eq!(admitted.disposition, OccurrenceDisposition::Pending);
    assert!(admitted.task.is_some());
    let wake = admitted.wake.expect("eligible catch-up creates a wake");

    let older_candidate = runtime
        .prepare_scheduled_occurrence(project, older_routine, now)
        .await?
        .expect("older occurrence must be recorded as skipped");
    let skipped = runtime
        .admit_scheduled_occurrence(project, older_candidate)
        .await?;
    assert_eq!(
        skipped.disposition,
        OccurrenceDisposition::Skipped {
            reason: hull_core::SkipReason::SupersededByCatchUp,
        }
    );
    assert!(skipped.task.is_none());
    assert!(skipped.wake.is_none());
    let wakes = runtime.pending_wakes_due(project, now, 10).await?;
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes.first().map(|intent| intent.id), Some(wake));
    for routine in [exact_routine, older_routine] {
        assert!(
            runtime
                .prepare_scheduled_occurrence(project, routine, now)
                .await?
                .is_none()
        );
        assert!(
            runtime
                .routine(project, routine)
                .await?
                .unwrap()
                .definition
                .next_due
                .is_none()
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

async fn create_one_off(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    at: Timestamp,
) -> Result<RoutineId, Box<dyn std::error::Error>> {
    let payload = runtime
        .author_routine_input(project, "Inspect the release plan".into())
        .await?;
    let id = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: at,
            definition: RoutineDefinition {
                id,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Release plan reviewed".into(),
                    done_condition: "The plan has been checked".into(),
                    payload,
                },
                recurrence: Recurrence::OneOff { at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await?;
    Ok(id)
}

async fn create_project_and_seat(
    runtime: &Runtime,
    directory: &TempDir,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), Box<dyn std::error::Error>> {
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Routine task project".into(),
            directory.path().to_path_buf(),
        )
        .await?;
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Routine owner".into(),
            "implementer".into(),
        )
        .await?;
    Ok(())
}

async fn admit_routine_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
) -> Result<(TaskId, WakeId), Box<dyn std::error::Error>> {
    let routine = RoutineId::new();
    let now = Timestamp::now();
    let authored = runtime
        .author_routine_input(project, "Inspect the current release plan".into())
        .await?;
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Release plan reviewed".into(),
                    done_condition: "The plan has been checked".into(),
                    payload: authored,
                },
                recurrence: Recurrence::OneOff { at: now },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await?;
    let task = TaskId::new();
    let wake = WakeId::new();
    let command_id = CommandId::new();
    runtime
        .run_routine_now(RunRoutineNowInput {
            command_id,
            routine,
            expected_revision: RoutineRevision::FIRST,
            requested_at: now,
            occurrence: Occurrence {
                id: OccurrenceId::new(),
                key: OccurrenceKey::RunNow {
                    command: command_id,
                },
                routine,
                routine_revision: RoutineRevision::FIRST,
                timing: OccurrenceTiming::RunNow { requested_at: now },
                disposition: OccurrenceDisposition::Pending,
                task: Some(task),
                wake: Some(wake),
                run: None,
                created_at: now,
                delivered_at: None,
                started_at: None,
                finished_at: None,
                result: None,
            },
            title: "Review release plan".into(),
        })
        .await?;
    Ok((task, wake))
}

async fn assert_reopened_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    wake: WakeId,
) -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = runtime.work_snapshot(project, task, 32).await?;
    assert_eq!(snapshot.task, task);
    assert_eq!(snapshot.owner, seat);
    assert_eq!(snapshot.outcome.as_deref(), Some("Release plan reviewed"));
    assert_eq!(
        snapshot.done_condition.as_deref(),
        Some("The plan has been checked")
    );
    assert_eq!(snapshot.state, hull_core::TaskState::Pending);
    assert!(snapshot.execution_input.is_some());
    let active = runtime.project_active_work_snapshot(project).await?;
    let active_task = active
        .items
        .iter()
        .find(|item| item.task == task)
        .expect("routine task remains admitted after Runtime reopen");
    assert_eq!(
        active_task.pending_obligations,
        Ok(PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![seat],
        })
    );
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await?
            .iter()
            .any(|pending| pending.id == wake
                && pending.target
                    == hull_core::WakeTarget::Project {
                        project,
                        task,
                        seat
                    })
    );
    Ok(())
}
