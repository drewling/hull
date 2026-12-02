use hull_core::CreateRoutineInput;
use hull_core::PendingWorkObligations;
use hull_core::{
    Actor, AwayIntervalId, BriefingKind, CommandId, MissedRunPolicy, Occurrence,
    OccurrenceDisposition, OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork,
    PresenceMode, ProjectId, Recurrence, RoutineDefinition, RoutineId, RoutineRevision, Scope,
    SeatId, TaskId, TaskState, Timestamp, WakeId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, SetPresenceInput, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use std::{fs, path::PathBuf, sync::Arc, time::Duration};
use tempfile::TempDir;
use tokio::sync::Notify;

struct ContextReadyRuntimeFixture {
    directory: TempDir,
    data_dir: PathBuf,
    project_root: PathBuf,
    runtime: Runtime,
    started: Arc<Notify>,
    release: Arc<Notify>,
    provider: Arc<ScriptedProvider>,
}

struct ContextReadyWakeFixture {
    directory: TempDir,
    data_dir: PathBuf,
    project_root: PathBuf,
    project: ProjectId,
    runtime: Runtime,
    wake: WakeId,
    task: TaskId,
    attempts: u32,
    started: Arc<Notify>,
    release: Arc<Notify>,
    provider: Arc<ScriptedProvider>,
}

async fn context_ready_runtime_fixture()
-> Result<ContextReadyRuntimeFixture, Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir)?;
    fs::create_dir_all(&project_root)?;
    let provider_id = ProviderId::from("routine-context-provider");
    let route = RouteId::from("routine-context-route");
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Routine resumed")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = Runtime::open_with_providers(
        &data_dir,
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "routine-context-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Routine context test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .await?;
    runtime.set_initial_host_provider_route_settings(HostProviderRouteSettings {
        default_route: Some(route),
        ..HostProviderRouteSettings::default()
    })?;
    Ok(ContextReadyRuntimeFixture {
        directory,
        data_dir,
        project_root,
        runtime,
        started,
        release,
        provider,
    })
}

async fn context_ready_wake_fixture() -> Result<ContextReadyWakeFixture, Box<dyn std::error::Error>>
{
    let runtime_fixture = context_ready_runtime_fixture().await?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime_fixture
        .runtime
        .create_project(
            project,
            "Context readiness".into(),
            runtime_fixture.project_root.clone(),
        )
        .await?;
    runtime_fixture
        .runtime
        .create_seat(project, seat, "Routine owner".into(), "implementer".into())
        .await?;
    let now = Timestamp::now();
    let routine = create_one_off(&runtime_fixture.runtime, project, seat, now).await?;
    let candidate = runtime_fixture
        .runtime
        .prepare_scheduled_occurrence(project, routine, now)
        .await?
        .expect("the scheduled occurrence is due");
    let admitted = runtime_fixture
        .runtime
        .admit_scheduled_occurrence(project, candidate)
        .await?;
    let wake = admitted.wake.expect("a due routine creates a project wake");
    let task = admitted.task.expect("a due routine creates project work");
    let attempts = runtime_fixture
        .runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await?
        .first()
        .expect("the new wake is pending")
        .attempts;
    Ok(ContextReadyWakeFixture {
        directory: runtime_fixture.directory,
        data_dir: runtime_fixture.data_dir,
        project_root: runtime_fixture.project_root,
        project,
        runtime: runtime_fixture.runtime,
        wake,
        task,
        attempts,
        started: runtime_fixture.started,
        release: runtime_fixture.release,
        provider: runtime_fixture.provider,
    })
}

async fn assert_wake_stays_pending(
    runtime: &Runtime,
    project: ProjectId,
    wake: WakeId,
    attempts: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let pending = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, wake);
    assert_eq!(pending[0].attempts, attempts);
    Ok(())
}

#[tokio::test]
async fn routine_task_identity_and_wake_remain_admitted_through_runtime_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let (task, wake) = admit_routine_task(&runtime, project, seat, "Release plan reviewed").await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);

    let reopened = Runtime::open_local(directory.path()).await?;
    assert_reopened_task(&reopened, project, seat, task, wake).await?;
    reopened.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn run_now_preserves_long_outcome_and_admits_a_bounded_title()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let outcome = format!("\n{}\nAdditional detail", "x".repeat(300));
    let (task, wake) = admit_routine_task(&runtime, project, seat, &outcome).await?;
    let snapshot = runtime.work_snapshot(project, task, 8).await?;
    assert_eq!(snapshot.outcome.as_deref(), Some(outcome.as_str()));
    assert_eq!(snapshot.title, format!("{}…", "x".repeat(256)));
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await?
            .iter()
            .any(|item| item.id == wake)
    );
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn scheduler_keeps_project_wake_pending_until_context_is_restored()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = context_ready_wake_fixture().await?;
    fixture.runtime.start_routine_scheduler()?;
    assert!(
        tokio::time::timeout(Duration::from_millis(250), fixture.started.notified())
            .await
            .is_err()
    );
    assert_wake_stays_pending(
        &fixture.runtime,
        fixture.project,
        fixture.wake,
        fixture.attempts,
    )
    .await?;

    let unavailable_root = fixture.directory.path().join("project-moved");
    fs::rename(&fixture.project_root, &unavailable_root)?;
    assert!(
        fixture
            .runtime
            .register_host_project_context(&fixture.data_dir, fixture.project)
            .await
            .is_err()
    );
    assert_wake_stays_pending(
        &fixture.runtime,
        fixture.project,
        fixture.wake,
        fixture.attempts,
    )
    .await?;

    fs::rename(&unavailable_root, &fixture.project_root)?;
    fixture
        .runtime
        .register_host_project_context(&fixture.data_dir, fixture.project)
        .await?;
    tokio::time::timeout(Duration::from_secs(10), fixture.started.notified())
        .await
        .expect("context registration wakes the scheduler for pending work");
    assert!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, Timestamp::now(), 10)
            .await?
            .is_empty()
    );
    fixture.release.notify_one();
    fixture.runtime.shutdown(ShutdownMode::Drain).await?;
    assert_eq!(
        fixture.provider.request_count(),
        1,
        "the wake is admitted only once"
    );
    Ok(())
}

#[tokio::test]
async fn scheduled_routine_completion_appears_in_return_briefing()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = context_ready_wake_fixture().await?;
    let interval = AwayIntervalId::new();
    let policy = fixture.runtime.away_policy().await?;
    fixture
        .runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .await?;
    let mut changes = fixture.runtime.subscribe_changes();
    fixture
        .runtime
        .register_host_project_context(&fixture.data_dir, fixture.project)
        .await?;
    fixture.runtime.start_routine_scheduler()?;
    tokio::time::timeout(Duration::from_secs(10), fixture.started.notified()).await?;
    fixture.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if fixture
                .runtime
                .work_snapshot(fixture.project, fixture.task, 8)
                .await?
                .state
                == TaskState::Completed
            {
                break Ok::<(), Box<dyn std::error::Error>>(());
            }
            changes.recv().await?;
        }
    })
    .await??;
    let policy = fixture.runtime.away_policy().await?;
    fixture
        .runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .await?;
    let briefing = fixture.runtime.away_briefing(interval).await?;
    assert!(
        briefing.items.iter().any(|item| {
            item.kind == BriefingKind::WorkCompleted && item.task == Some(fixture.task)
        }),
        "the completed routine work is reported on return"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn one_off_catch_up_includes_exactly_24_hours_but_skips_older_work()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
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

#[tokio::test]
async fn initially_paused_routine_does_not_catch_up_on_resume()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let created = Timestamp::from_utc("2024-05-01T10:00:00Z".parse()?).unwrap();
    let due = Timestamp::from_utc("2024-05-01T11:00:00Z".parse()?).unwrap();
    let resumed = Timestamp::from_utc("2024-05-01T12:00:00Z".parse()?).unwrap();
    let payload = runtime
        .author_routine_input(project, "Inspect the release plan".into())
        .await?;
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: created,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Release plan reviewed".into(),
                    done_condition: "The plan has been checked".into(),
                    payload,
                },
                recurrence: Recurrence::OneOff { at: due },
                enabled: false,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await?;
    assert!(
        runtime
            .prepare_scheduled_occurrence(project, routine, due)
            .await?
            .is_none()
    );
    runtime
        .set_routine_paused(hull_core::SetRoutinePausedInput {
            routine,
            expected_revision: RoutineRevision::FIRST,
            paused_at: resumed,
            paused: false,
        })
        .await?;
    let candidate = runtime
        .prepare_scheduled_occurrence(project, routine, resumed)
        .await?
        .expect("the paused occurrence must be recorded");
    let occurrence = runtime
        .admit_scheduled_occurrence(project, candidate)
        .await?;
    assert_eq!(
        occurrence.disposition,
        OccurrenceDisposition::Skipped {
            reason: hull_core::SkipReason::RoutinePaused,
        }
    );
    assert!(occurrence.task.is_none());
    assert!(occurrence.wake.is_none());
    assert!(
        runtime
            .pending_wakes_due(project, resumed, 10)
            .await?
            .is_empty()
    );
    let daily = RoutineId::new();
    let payload = runtime
        .author_routine_input(project, "Inspect the release plan".into())
        .await?;
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: created,
            definition: RoutineDefinition {
                id: daily,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Release plan reviewed".into(),
                    done_condition: "The plan has been checked".into(),
                    payload,
                },
                recurrence: Recurrence::Daily {
                    at_local: jiff::civil::time(11, 0, 0, 0),
                    zone: hull_core::ValidatedZone::parse("UTC")?,
                },
                enabled: false,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await?;
    assert!(
        runtime
            .prepare_scheduled_occurrence(project, daily, due)
            .await?
            .is_none()
    );
    runtime
        .set_routine_paused(hull_core::SetRoutinePausedInput {
            routine: daily,
            expected_revision: RoutineRevision::FIRST,
            paused_at: resumed,
            paused: false,
        })
        .await?;
    let candidate = runtime
        .prepare_scheduled_occurrence(project, daily, resumed)
        .await?
        .expect("the paused daily occurrence must be recorded");
    let occurrence = runtime
        .admit_scheduled_occurrence(project, candidate)
        .await?;
    assert_eq!(
        occurrence.disposition,
        OccurrenceDisposition::Skipped {
            reason: hull_core::SkipReason::RoutinePaused,
        }
    );
    assert!(occurrence.task.is_none());
    assert!(occurrence.wake.is_none());
    let next_day = Timestamp::from_utc("2024-05-02T11:00:00Z".parse()?).unwrap();
    let candidate = runtime
        .prepare_scheduled_occurrence(project, daily, next_day)
        .await?
        .expect("the next eligible daily occurrence is due");
    let occurrence = runtime
        .admit_scheduled_occurrence(project, candidate)
        .await?;
    assert_eq!(occurrence.disposition, OccurrenceDisposition::Pending);
    assert!(occurrence.task.is_some());
    assert!(occurrence.wake.is_some());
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
            project,
            "Routine task project".into(),
            directory.path().to_path_buf(),
        )
        .await?;
    runtime
        .create_seat(project, seat, "Routine owner".into(), "implementer".into())
        .await?;
    Ok(())
}

async fn admit_routine_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    outcome: &str,
) -> Result<(TaskId, WakeId), Box<dyn std::error::Error>> {
    let routine = RoutineId::new();
    let now = Timestamp::now();
    let authored = runtime
        .author_routine_input(project, "Inspect the current release plan".into())
        .await?;
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: outcome.into(),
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
        .run_routine_now(Occurrence {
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
            started_at: None,
            finished_at: None,
            result: None,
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
