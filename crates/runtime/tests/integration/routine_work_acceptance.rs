use hull_core::CreateRoutineInput;
use hull_core::PendingWorkObligations;
use hull_core::{
    CommandId, DecisionAnswer, DecisionResponsePayload, DecisionValue, MissedRunPolicy, Occurrence,
    OccurrenceDisposition, OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork,
    ProjectId, Recurrence, RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, TaskId,
    Timestamp, WakeId,
};
use hull_providers::RouteId;
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, HostProviderRouteSettings,
    Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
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
    attempts: u32,
    started: Arc<Notify>,
    release: Arc<Notify>,
    provider: Arc<ScriptedProvider>,
}

type GatedRuntime = (Runtime, Arc<Notify>, Arc<Notify>, Arc<ScriptedProvider>);

async fn context_ready_runtime_fixture()
-> Result<ContextReadyRuntimeFixture, Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir)?;
    fs::create_dir_all(&project_root)?;
    let (runtime, started, release, provider) = open_gated_runtime(&data_dir).await?;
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

/// Opens a Runtime whose only provider holds its first turn until released.
async fn open_gated_runtime(
    data_dir: &std::path::Path,
) -> Result<GatedRuntime, Box<dyn std::error::Error>> {
    let route = RouteId::from("routine-context-route");
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Routine resumed")])
            .with_gate(started.clone(), release.clone()),
    );
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "routine-context-provider",
        "routine-context-model",
        provider.clone(),
    );
    let runtime = Runtime::open_with_providers(data_dir, routes, providers).await?;
    runtime.set_initial_host_provider_route_settings(HostProviderRouteSettings {
        default_route: Some(route),
        ..HostProviderRouteSettings::default()
    })?;
    Ok((runtime, started, release, provider))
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
    let wake = admitted
        .and_then(|run| run.wake)
        .expect("a due routine creates a project wake");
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
async fn scheduler_keeps_project_wake_pending_until_context_is_restored()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = context_ready_wake_fixture().await?;
    fixture.runtime.start_routine_scheduler(None)?;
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
pub(super) async fn create_one_off(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    at: Timestamp,
) -> Result<RoutineId, Box<dyn std::error::Error>> {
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
                    done_condition: Some("The plan has been checked".into()),
                    instruction: "Inspect the release plan".into(),
                },
                recurrence: Recurrence::OneOff { at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
                report_requested: false,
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

const ORIGINAL_INSTRUCTION: &str = "Inspect the current release plan";

fn texts(messages: &[hull_core::Message]) -> Vec<&str> {
    messages
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Saves a new routine revision whose instruction differs from the one its tasks were given.
async fn edit_routine_instruction(
    runtime: &Runtime,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut definition = runtime
        .list_routines(project, 0, 10)
        .await?
        .routines
        .pop()
        .expect("the routine exists")
        .definition;
    let expected_revision = definition.revision;
    definition.revision = expected_revision.next().expect("a next revision");
    definition.work.instruction = "Rewrite the release plan".into();
    // Not due again during the test, so only the already-created task can run.
    definition.recurrence = Recurrence::OneOff {
        at: Timestamp::from_utc(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24))
            .expect("a valid time"),
    };
    definition.next_due = None;
    runtime
        .edit_routine(hull_core::EditRoutineInput {
            routine: definition.id,
            expected_revision,
            scheduled_at: Timestamp::now(),
            definition,
        })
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
    let scheduled_at = Timestamp::from_utc(
        now.as_utc()
            .checked_add(jiff::SignedDuration::from_hours(24))
            .expect("the future routine time fits Jiff's range"),
    )
    .expect("the future routine time fits persisted timestamp range");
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
                    done_condition: Some("The plan has been checked".into()),
                    instruction: ORIGINAL_INSTRUCTION.into(),
                },
                // This helper explicitly starts its occurrence below. Keeping its saved schedule
                // in the future prevents the scheduler from starting an unrelated second run.
                recurrence: Recurrence::OneOff { at: scheduled_at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
                report_requested: false,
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
    assert_eq!(
        snapshot.input.as_deref().map(texts),
        Some(vec![ORIGINAL_INSTRUCTION])
    );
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

#[tokio::test]
async fn routine_task_identity_and_wake_remain_admitted_through_runtime_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    let (task, wake) = admit_routine_task(&runtime, project, seat, "Release plan reviewed").await?;
    edit_routine_instruction(&runtime, project).await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);

    let reopened = Runtime::open_local(directory.path()).await?;
    assert_reopened_task(&reopened, project, seat, task, wake).await?;
    reopened.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn queued_routine_task_starts_after_reopen_from_its_original_instruction()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = context_ready_runtime_fixture().await?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    fixture
        .runtime
        .create_project(project, "Queued work".into(), fixture.project_root.clone())
        .await?;
    fixture
        .runtime
        .create_seat(project, seat, "Routine owner".into(), "implementer".into())
        .await?;
    admit_routine_task(&fixture.runtime, project, seat, "Release plan reviewed").await?;
    edit_routine_instruction(&fixture.runtime, project).await?;
    fixture.runtime.shutdown(ShutdownMode::Drain).await?;
    drop(fixture.runtime);
    assert_eq!(
        fixture.provider.request_count(),
        0,
        "the task was only queued"
    );

    let (reopened, started, release, provider) = open_gated_runtime(&fixture.data_dir).await?;
    reopened.start_routine_scheduler(None)?;
    reopened
        .register_host_project_context(&fixture.data_dir, project)
        .await?;
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("the queued task starts after reopening");
    release.notify_one();
    reopened.shutdown(ShutdownMode::Drain).await?;
    provider.requests(|requests| {
        assert_eq!(requests.len(), 1, "the queued task starts once");
        let user_texts: Vec<&str> = requests[0]
            .messages
            .iter()
            .filter(|message| message.role() == hull_core::Role::User)
            .flat_map(|message| texts(std::slice::from_ref(message)))
            .collect();
        assert_eq!(
            user_texts
                .iter()
                .filter(|text| text.contains(ORIGINAL_INSTRUCTION))
                .count(),
            1,
            "the seat receives the task's own instruction once: {user_texts:?}"
        );
        assert!(
            !user_texts
                .iter()
                .any(|text| text.contains("Rewrite the release plan")),
            "a later routine edit does not change a created task"
        );
    });
    Ok(())
}

#[tokio::test]
async fn an_answer_to_a_routines_question_continues_its_work()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let (project, seat) = (ProjectId::new(), SeatId::new());
    let route = RouteId::from("routine-question-route");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({"question": "Ship the plan?", "options": ["Yes", "No"]}),
        ),
        text_turn("Plan shipped"),
    ]));
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "routine-question-provider",
        "routine-question-model",
        provider.clone(),
    );
    let runtime = Runtime::open_with_providers(directory.path(), routes, providers).await?;
    runtime.set_initial_host_provider_route_settings(HostProviderRouteSettings {
        default_route: Some(route),
        ..HostProviderRouteSettings::default()
    })?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    runtime
        .register_host_project_context(directory.path(), project)
        .await?;
    let mut changes = runtime.subscribe_changes();
    runtime.start_routine_scheduler(None)?;
    let (task, _) = admit_routine_task(&runtime, project, seat, "Release plan reviewed").await?;

    let context = DecisionReadContext::for_local_user(vec![project])?;
    let question = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            changes.recv().await.unwrap();
            let idle = runtime
                .seat_view_snapshot(project, 10)
                .await
                .unwrap()
                .seats
                .iter()
                .all(|view| view.execution == hull_core::ExecutionState::Idle);
            let inbox = runtime
                .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
                .await
                .unwrap();
            if let (true, Some(decision)) = (idle, inbox.decisions.into_iter().next()) {
                break decision.request;
            }
        }
    })
    .await?;
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: question.id,
                command: CommandId::new(),
                actor: hull_core::Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: question.response_options[0].id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Yes".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(WakeId::new()),
        })
        .await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while runtime
            .work_snapshot(project, task, 10)
            .await
            .unwrap()
            .state
            != hull_core::TaskState::Completed
        {
            changes.recv().await.unwrap();
        }
    })
    .await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    provider.requests(|requests| {
        assert_eq!(requests.len(), 2, "the answer starts one more turn");
        assert!(format!("{:?}", requests[1].messages).contains("Ship the plan?"));
    });
    Ok(())
}

#[tokio::test]
async fn skipped_routine_time_stays_skipped_after_reopen_and_the_next_one_runs()
-> Result<(), Box<dyn std::error::Error>> {
    let at = |text: &str| Timestamp::from_utc(text.parse().unwrap()).unwrap();
    let directory = TempDir::new()?;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let routine = RoutineId::new();
    let runtime = Runtime::open_local(directory.path()).await?;
    create_project_and_seat(&runtime, &directory, project, seat).await?;
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: at("2026-01-01T00:00:00Z"),
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None)?,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Daily report".into(),
                    done_condition: Some("The report is written".into()),
                    instruction: "Write the daily report".into(),
                },
                recurrence: Recurrence::Daily {
                    at_local: jiff::civil::time(9, 0, 0, 0),
                    zone: hull_core::ValidatedZone::parse("UTC")?,
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
                report_requested: false,
            },
        })
        .await?;
    let skipped = runtime
        .routine(project, routine)
        .await?
        .and_then(|item| item.definition.next_due)
        .expect("a daily routine has a next time");
    assert_eq!(skipped.resolved_at, Some(at("2026-01-01T09:00:00Z")));

    runtime
        .skip_next_routine_run(project, skipped.clone())
        .await?;
    let repeated = runtime
        .skip_next_routine_run(project, skipped)
        .await
        .expect_err("a repeated skip must not skip a second time");
    assert!(repeated.is_revision_conflict());
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);

    let reopened = Runtime::open_local(directory.path()).await?;
    let next = reopened
        .routine(project, routine)
        .await?
        .and_then(|item| item.definition.next_due)
        .expect("the routine keeps its schedule");
    assert_eq!(next.resolved_at, Some(at("2026-01-02T09:00:00Z")));
    assert!(
        reopened
            .prepare_scheduled_occurrence(project, routine, at("2026-01-01T12:00:00Z"))
            .await?
            .is_none(),
        "the skipped time does not run"
    );
    let input = reopened
        .prepare_scheduled_occurrence(project, routine, at("2026-01-02T09:30:00Z"))
        .await?
        .expect("the following time is due");
    let started = reopened
        .admit_scheduled_occurrence(project, input)
        .await?
        .expect("the following time runs");
    assert!(matches!(
        started.timing,
        OccurrenceTiming::Scheduled {
            resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
        } if scheduled_for == at("2026-01-02T09:00:00Z")
    ));
    // Simulate losing Hull during two consecutive scheduled runs. Each restart leaves
    // the interrupted occurrence alone and admits exactly the following day.
    let mut current = reopened;
    let mut occurrence = started;
    for due in ["2026-01-03T09:00:00Z", "2026-01-04T09:00:00Z"] {
        current.shutdown(ShutdownMode::Drain).await?;
        drop(current);
        hull_store::Store::open(directory.path().join("hull.sqlite"))?.begin_run(
            &hull_core::NewRun {
                id: hull_core::RunId::new(),
                target: hull_core::RunTarget::Project {
                    project,
                    task: occurrence.task.unwrap(),
                },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            },
        )?;
        current = Runtime::open_local(directory.path()).await?;
        let record = current.routine(project, routine).await?.unwrap();
        let last = record.last_run.unwrap();
        assert_eq!(last.occurrence, occurrence.id);
        assert_eq!(last.state, hull_core::RoutineLastRunState::Interrupted);
        assert_eq!(
            record.definition.next_due.unwrap().resolved_at,
            Some(at(due))
        );
        let input = current
            .prepare_scheduled_occurrence(project, routine, at(due))
            .await?
            .unwrap();
        occurrence = current
            .admit_scheduled_occurrence(project, input)
            .await?
            .unwrap();
        assert_ne!(occurrence.id, last.occurrence);
    }
    current.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}
