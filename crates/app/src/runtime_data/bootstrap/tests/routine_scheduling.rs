use super::super::{RuntimeHostData, RuntimeProjectData, SeatMessageResult};
use hull_core::{
    Actor, AwayIntervalId, BriefingKind, CommandId, ContentHash, PresenceMode, ProjectId,
    ProjectRelativePath, Recurrence, RoutineId, RoutineLastRunState, RunId, RunState, SeatId,
    SetPresenceInput, SourceRevision, Timestamp,
};
use hull_runtime::testing::{ScriptedProvider, text_turn, tool_turn};
use hull_runtime::{
    ConfiguredRouteSummary, CredentialRef, DecisionReadContext, HostProviderRouteSettings,
    ProviderId, ProviderRegistration, Route, RouteId, RunAdmitted, Runtime, RuntimeChange,
    ShutdownMode, Store, ToolRegistration, WakeDispatchInput, WakeDispatchOutcome, WakeIntent,
};
use std::{path::Path, sync::Arc, time::Duration};

mod restart;

struct RoutineProofFixture {
    _directory: tempfile::TempDir,
    executor: tokio::runtime::Runtime,
    runtime: Runtime,
    data: RuntimeProjectData,
    project: ProjectId,
    target: SeatId,
    lead: SeatId,
    route: RouteId,
    scheduled_at: Timestamp,
    provider: Arc<ScriptedProvider>,
}

impl RoutineProofFixture {
    fn new() -> Self {
        Self::with_declared_result(false)
    }

    fn with_declared_result(declare_result: bool) -> Self {
        let directory = tempfile::tempdir().expect("isolated routine proof directory");
        let root = directory.path().to_path_buf();
        let project = ProjectId::new();
        let target = SeatId::new();
        let route = RouteId::from("routine-proof-route");
        let scheduled_at = Timestamp::now();
        let provider = scripted_provider(target, scheduled_at, declare_result);
        let runtime = runtime_with_routine_tool(&root, project, route.clone(), provider.clone());
        let settings = route_settings(route.clone());
        runtime
            .set_initial_host_provider_route_settings(settings.clone())
            .expect("initial host route settings");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Tokio executor");
        executor.block_on(async {
            runtime
                .create_project(
                    CommandId::new(),
                    project,
                    "Routine proof".into(),
                    root.clone(),
                )
                .await
                .expect("scratch project");
            runtime
                .create_seat(
                    CommandId::new(),
                    project,
                    target,
                    "Support triage".into(),
                    "worker".into(),
                )
                .await
                .expect("requested routine seat");
        });
        let lead = executor
            .block_on(runtime.ensure_default_project_lead(project))
            .expect("designated project lead")
            .designation
            .seat
            .expect("lead seat");
        let data = RuntimeProjectData {
            host: RuntimeHostData::for_test(
                runtime.clone(),
                executor.handle().clone(),
                project,
                settings,
            ),
            project,
            project_name: "Routine proof".into(),
            root_recovery_test_gate: Arc::new(std::sync::Mutex::new(None)),
        };
        Self {
            _directory: directory,
            executor,
            runtime,
            data,
            project,
            target,
            lead,
            route,
            scheduled_at,
            provider,
        }
    }
}

fn scripted_provider(
    target: SeatId,
    scheduled_at: Timestamp,
    declare_result: bool,
) -> Arc<ScriptedProvider> {
    let rendered_at = scheduled_at.as_utc().to_string();
    let rendered_at = rendered_at
        .strip_suffix('Z')
        .map_or(rendered_at.clone(), |utc| format!("{utc}+00:00"));
    let call_id = uuid::Uuid::new_v4().to_string();
    let arguments = serde_json::json!({
        "title": "Review support tickets",
        "instruction": "Review the queued support tickets and summarize urgent cases.",
        "target": target.to_string(),
        "schedule_kind": "one_off",
        "at": rendered_at,
    });
    Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(&call_id, "project.create_routine", arguments),
            text_turn("Routine saved."),
            if declare_result {
                tool_turn(
                    "routine-result",
                    "project.complete_work",
                    serde_json::json!({"result": "Two urgent support tickets need attention."}),
                )
            } else {
                text_turn("Scheduled work completed.")
            },
            text_turn("Scheduled work completed."),
        ])
        .with_input_tokens(1),
    )
}

fn runtime_with_routine_tool(
    root: &Path,
    project: ProjectId,
    route: RouteId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let store = Store::open(root.join("hull.sqlite")).expect("scratch store");
    Runtime::new_with_tools(
        store,
        root.join("artifacts"),
        vec![Route::new(
            route,
            ProviderId::from("routine-proof-provider"),
            "https://example.invalid",
            "fixture-model",
            Some(CredentialRef::from("fixture-credential")),
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("routine-proof-provider"),
            name: "Routine proof provider".into(),
            adapter: provider,
        }],
        vec![
            ToolRegistration::project_create_routine(project),
            ToolRegistration::project_complete_work(project),
        ],
        None,
    )
    .expect("runtime with project routine tool")
}

fn route_settings(route: RouteId) -> HostProviderRouteSettings {
    HostProviderRouteSettings {
        default_route: Some(route.clone()),
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("routes/routine-proof.toml").expect("route path"),
            ContentHash::sha256(b"routine proof route"),
        )),
        request_defaults: Vec::new(),
        configured_routes: vec![route.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route,
            provider_id: "routine-proof-provider".into(),
            credential_route: None,
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            allows_keyless: false,
            has_credential_metadata: true,
        }],
        provider_config_unavailable: false,
    }
}

async fn prepare_due_wake(fixture: &RoutineProofFixture, routine: RoutineId) -> WakeIntent {
    let now = Timestamp::now();
    let candidate = fixture
        .runtime
        .prepare_scheduled_occurrence(fixture.project, routine, now)
        .await
        .expect("prepare scheduled occurrence")
        .expect("persisted one-off routine is due");
    let occurrence = fixture
        .runtime
        .admit_scheduled_occurrence(fixture.project, candidate)
        .await
        .expect("admit due one-off occurrence");
    assert_eq!(occurrence.routine, routine);
    let task = occurrence.task.expect("scheduled occurrence has task");
    let wake_id = occurrence.wake.expect("scheduled occurrence has wake");
    fixture
        .runtime
        .pending_wakes_due(fixture.project, now, 25)
        .await
        .expect("read admitted scheduled wake")
        .into_iter()
        .find(|wake| wake.id == wake_id && matches!(wake.target, hull_core::WakeTarget::Project { task: target_task, .. } if target_task == task))
        .expect("admitted wake is durably due")
}

async fn scheduled_admission(
    admitted: &mut tokio::sync::broadcast::Receiver<RunAdmitted>,
    project: ProjectId,
    wake: &WakeIntent,
    target: SeatId,
) -> RunAdmitted {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match admitted.recv().await {
                Ok(event)
                    if event.project == Some(project)
                        && matches!(wake.target, hull_core::WakeTarget::Project { task, .. } if event.task == Some(task))
                        && event.owner == target =>
                {
                    return event;
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("run-admission subscription closed")
                }
            }
        }
    })
    .await
    .expect("scheduled task is admitted for its target seat")
}

async fn wait_for_terminal_run(
    changes: &mut tokio::sync::broadcast::Receiver<RuntimeChange>,
    run: RunId,
) -> RunState {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match changes.recv().await {
                Ok(RuntimeChange::Run(change)) if change.run == run => {
                    if let Some(state) = change.state
                        && state != RunState::Running
                    {
                        return state;
                    }
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("runtime change subscription closed")
                }
            }
        }
    })
    .await
    .expect("scheduled run reaches a terminal state")
}

async fn fire_one_off(fixture: &RoutineProofFixture, submitted_run: RunId, routine: RoutineId) {
    let mut admitted = fixture.runtime.subscribe_run_admitted();
    let wake = prepare_due_wake(fixture, routine).await;
    assert!(
        matches!(wake.target, hull_core::WakeTarget::Project { project, seat, .. } if project == fixture.project && seat == fixture.target)
    );
    let outcome = fixture
        .runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(fixture.project),
            wake: wake.clone(),
            generate_command_id: CommandId::new(),
            route: Some(fixture.route.clone()),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .expect("dispatch scheduled occurrence");
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { wake: id } if id == wake.id));
    let run = scheduled_admission(&mut admitted, fixture.project, &wake, fixture.target).await;
    assert_ne!(run.run, submitted_run);
    assert_fired_once(fixture).await;
}

async fn assert_fired_once(fixture: &RoutineProofFixture) {
    let page = fixture
        .runtime
        .list_routines(fixture.project, 0, 25)
        .await
        .expect("read routine after scheduled run");
    let routine = page.routines.first().expect("one persisted routine");
    assert!(routine.definition.next_due.is_none());
    assert!(matches!(routine.last_run, Some(last) if last.state == RoutineLastRunState::Ok));
    let pending = fixture
        .runtime
        .pending_wakes_due(fixture.project, Timestamp::now(), 25)
        .await
        .expect("read remaining due wakes");
    assert!(!pending.iter().any(|wake| matches!(wake.target, hull_core::WakeTarget::Project { seat, .. } if seat == fixture.target)));
}

#[test]
fn lead_tool_persists_and_dispatches_one_off_routine_to_requested_project_seat() {
    let fixture = RoutineProofFixture::new();
    fixture.executor.block_on(async {
        let submitted_run = RunId::new();
        let (sent_to, result) = fixture
            .data
            .send_routine_intent_to_lead(
                "Review support tickets once now".into(),
                Some(fixture.target),
                Some(fixture.lead),
                submitted_run,
            )
            .await
            .expect("routine intent reaches current project lead");
        assert_eq!(sent_to, fixture.lead);
        let SeatMessageResult::Started(started) = result else {
            panic!("routine intent starts project-lead work");
        };
        assert_eq!(started.owner, fixture.lead);
        assert_eq!(started.run, submitted_run);
        tokio::time::timeout(Duration::from_secs(10), started.completion)
            .await
            .expect("project-lead tool result completes")
            .expect("project-lead completion channel")
            .expect("project-lead run completes");
        let routine = assert_persisted_one_off(&fixture).await;
        fire_one_off(&fixture, submitted_run, routine).await;
        assert!(fixture.provider.request_count() >= 3);
        fixture
            .runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("drain routine proof runtime");
    });
}

#[test]
fn lead_one_off_routine_runs_through_the_app_wake_consumer_once() {
    let fixture = RoutineProofFixture::new();
    fixture.executor.block_on(async {
        let mut admitted = fixture.runtime.subscribe_run_admitted();
        let mut changes = fixture.runtime.subscribe_changes();
        let submitted_run = RunId::new();
        let (sent_to, result) = fixture
            .data
            .send_routine_intent_to_lead(
                "Review support tickets once now".into(),
                Some(fixture.target),
                Some(fixture.lead),
                submitted_run,
            )
            .await
            .expect("routine intent reaches current project lead");
        assert_eq!(sent_to, fixture.lead);
        let SeatMessageResult::Started(started) = result else {
            panic!("routine intent starts project-lead work");
        };
        assert_eq!(started.owner, fixture.lead);
        assert_eq!(started.run, submitted_run);
        tokio::time::timeout(Duration::from_secs(10), started.completion)
            .await
            .expect("project-lead tool result completes")
            .expect("project-lead completion channel")
            .expect("project-lead run completes");
        let routine = assert_persisted_one_off(&fixture).await;
        let wake = prepare_due_wake(&fixture, routine).await;
        assert!(matches!(wake.target, hull_core::WakeTarget::Project { project, seat, .. } if project == fixture.project && seat == fixture.target));

        let contexts = fixture.data.host.project_contexts.clone();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        // Exercise the app's production consumer path instead of dispatching through Runtime directly.
        let consumer = tokio::spawn(super::super::wake_consumer::run(contexts, fixture.runtime.clone(), Some(fixture.route.clone()), stop_rx));
        let run = scheduled_admission(&mut admitted, fixture.project, &wake, fixture.target).await;
        assert_ne!(run.run, submitted_run);
        assert_eq!(
            wait_for_terminal_run(&mut changes, run.run).await,
            RunState::Completed
        );
        assert_fired_once(&fixture).await;
        assert_eq!(fixture.provider.request_count(), 3);
        stop_tx.send(()).expect("stop app wake consumer");
        consumer.await.expect("app wake consumer exits cleanly");
        fixture
            .runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("drain routine proof runtime");
    });
}

#[test]
fn scheduled_routine_declared_result_reaches_away_briefing_and_survives_reopen() {
    let fixture = RoutineProofFixture::with_declared_result(true);
    fixture.executor.block_on(async {
        let routine = create_routine_via_lead(&fixture).await;
        let interval = AwayIntervalId::new();
        set_routine_test_presence(&fixture.runtime, PresenceMode::Away, interval).await;
        let mut admitted = fixture.runtime.subscribe_run_admitted();
        let mut changes = fixture.runtime.subscribe_changes();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let consumer = tokio::spawn(super::super::wake_consumer::run(
            fixture.data.host.project_contexts.clone(),
            fixture.runtime.clone(),
            Some(fixture.route.clone()),
            stopped,
        ));
        fixture.runtime.start_routine_scheduler().unwrap();
        let run = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let event = admitted.recv().await.unwrap();
                if event.project == Some(fixture.project) && event.owner == fixture.target {
                    break event;
                }
            }
        })
        .await
        .expect("scheduler should admit the routine to its target seat");
        let state = wait_for_terminal_run(&mut changes, run.run).await;
        let record = fixture
            .runtime
            .run_record(Some(fixture.project), run.run)
            .await
            .unwrap();
        assert_eq!(state, RunState::Completed, "scheduled run: {record:?}");
        let task = run.task.expect("scheduled work has a task");
        assert_routine_result_and_briefing(&fixture.runtime, fixture.project, task, interval).await;
        assert_eq!(fixture.provider.request_count(), 4);
        stop.send(()).unwrap();
        consumer.await.unwrap();
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert_routine_result_after_reopen(&fixture, routine, task, run.run, interval).await;
    });
}

async fn create_routine_via_lead(fixture: &RoutineProofFixture) -> RoutineId {
    let run = RunId::new();
    let (_, result) = fixture
        .data
        .send_routine_intent_to_lead(
            "Review support tickets once now".into(),
            Some(fixture.target),
            Some(fixture.lead),
            run,
        )
        .await
        .unwrap();
    let SeatMessageResult::Started(started) = result else {
        panic!("routine intent should start lead work");
    };
    tokio::time::timeout(Duration::from_secs(10), started.completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_persisted_one_off(fixture).await
}

async fn set_routine_test_presence(
    runtime: &Runtime,
    mode: PresenceMode,
    interval: AwayIntervalId,
) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode,
            interval: Some(interval),
        })
        .await
        .unwrap();
}

async fn assert_routine_result_and_briefing(
    runtime: &Runtime,
    project: ProjectId,
    task: hull_core::TaskId,
    interval: AwayIntervalId,
) {
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(
        snapshot
            .completion
            .as_ref()
            .map(|item| item.result.as_str()),
        Some("Two urgent support tickets need attention.")
    );
    set_routine_test_presence(runtime, PresenceMode::Present, interval).await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let briefing = runtime.away_briefing(&context, interval).await.unwrap();
    assert!(briefing.items.iter().any(|item| item.task == Some(task)
        && item.kind == BriefingKind::WorkCompleted
        && item.detail.as_deref() == Some("Two urgent support tickets need attention.")));
}

async fn assert_routine_result_after_reopen(
    fixture: &RoutineProofFixture,
    routine: RoutineId,
    task: hull_core::TaskId,
    run: RunId,
    interval: AwayIntervalId,
) {
    let root = fixture._directory.path();
    let reopened = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let snapshot = reopened
        .work_snapshot(fixture.project, task, 100)
        .await
        .unwrap();
    assert_eq!(
        snapshot
            .completion
            .as_ref()
            .map(|item| item.result.as_str()),
        Some("Two urgent support tickets need attention.")
    );
    let context = DecisionReadContext::for_local_user(vec![fixture.project]).unwrap();
    let briefing = reopened.away_briefing(&context, interval).await.unwrap();
    assert!(briefing.items.iter().any(|item| item.task == Some(task)
        && item.kind == BriefingKind::WorkCompleted
        && item.detail.as_deref() == Some("Two urgent support tickets need attention.")));
    let page = reopened
        .list_routines(fixture.project, 0, 25)
        .await
        .unwrap();
    assert!(page.routines.iter().any(|item| {
        item.definition.id == routine
            && item
                .last_run
                .is_some_and(|last| last.task == task && last.run == run)
    }));
    assert!(
        reopened
            .prepare_scheduled_occurrence(fixture.project, routine, Timestamp::now())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .pending_wakes_due(fixture.project, Timestamp::now(), 25)
            .await
            .unwrap()
            .is_empty()
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn assert_persisted_one_off(fixture: &RoutineProofFixture) -> RoutineId {
    let page = fixture
        .runtime
        .list_routines(fixture.project, 0, 25)
        .await
        .expect("persisted project routines");
    assert_eq!(page.routines.len(), 1);
    let routine = page.routines.first().expect("persisted one-off routine");
    assert_eq!(routine.definition.scope.project(), fixture.project);
    assert_eq!(routine.definition.target, fixture.target);
    assert_eq!(routine.definition.work.outcome, "Review support tickets");
    assert!(matches!(
        &routine.definition.recurrence,
        Recurrence::OneOff { at } if *at == fixture.scheduled_at
    ));
    assert!(routine.deleted_at.is_none());
    routine.definition.id
}
