use std::{path::Path, sync::Arc};

use hull_core::{
    MissedRunPolicy, ProjectId, Recurrence, RoutineId, Scope, SeatId, Timestamp, WakeId,
};
use hull_runtime::{
    HostProviderRouteSettings, Provider, ProviderId, ProviderRegistration, Route, RouteId, Runtime,
    ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
struct ForegroundFixture {
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    provider: Arc<ScriptedProvider>,
}

async fn foreground_fixture(directory: &Path, scripted: ScriptedProvider) -> ForegroundFixture {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let route_id = RouteId::from("foreground-test-route");
    let provider_id = ProviderId::from("foreground-test-provider");
    let scripted = Arc::new(scripted);
    let adapter: Arc<dyn Provider> = scripted.clone();
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
    );
    let provider = ProviderRegistration {
        id: provider_id,
        name: "foreground-test-provider".into(),
        adapter: adapter.clone(),
    };
    let runtime = Runtime::open_with_providers(directory, vec![route.clone()], vec![provider])
        .await
        .expect("construct fake-provider Runtime");
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone()],
            ..HostProviderRouteSettings::default()
        })
        .expect("set fake-provider route selection");
    runtime
        .create_project(
            project,
            "Foreground routine wake test".into(),
            directory.to_path_buf(),
        )
        .await
        .expect("create project");
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .expect("create seat");

    ForegroundFixture {
        runtime,
        project,
        seat,
        provider: scripted,
    }
}

async fn create_routine(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    scheduled_at: Timestamp,
) -> RoutineId {
    use hull_core::{PinnedRoutineWork, RoutineDefinition, RoutineRevision};

    let routine = RoutineId::new();
    runtime
        .create_routine(hull_core::CreateRoutineInput {
            scheduled_at,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).expect("valid project scope"),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply with hi".into(),
                    done_condition: Some("A short reply is recorded".into()),
                    instruction: "Reply with hi.".into(),
                },
                recurrence: Recurrence::OneOff { at: scheduled_at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
                report_requested: false,
            },
        })
        .await
        .expect("create one-off routine");
    routine
}

async fn admit_routine(
    runtime: &Runtime,
    project: ProjectId,
    routine: RoutineId,
    admission_at: Timestamp,
) -> WakeId {
    let occurrence = runtime
        .prepare_scheduled_occurrence(project, routine, admission_at)
        .await
        .expect("prepare due routine occurrence")
        .expect("routine is due at the requested admission time");
    runtime
        .admit_scheduled_occurrence(project, occurrence)
        .await
        .expect("admit routine occurrence")
        .expect("routine run starts")
        .wake
        .expect("routine occurrence creates a wake")
}

#[tokio::test]
async fn foreground_tick_dispatches_routine_admitted_after_an_empty_tick() {
    let directory = tempfile::tempdir().expect("temporary foreground data directory");
    let fixture = foreground_fixture(
        directory.path(),
        ScriptedProvider::new(vec![text_turn("hi")]),
    )
    .await;

    let scheduled_at = Timestamp::now();
    let before_due =
        Timestamp::from_utc(scheduled_at.as_utc() - jiff::SignedDuration::from_secs(1)).unwrap();
    let routine = create_routine(
        &fixture.runtime,
        fixture.project,
        fixture.seat,
        scheduled_at,
    )
    .await;
    assert!(
        fixture
            .runtime
            .prepare_scheduled_occurrence(fixture.project, routine, before_due)
            .await
            .expect("check the routine before its due time")
            .is_none(),
        "the routine must not be admitted before it is due"
    );
    assert!(
        !super::super::pipe::process_foreground_tick(&fixture.runtime, fixture.project,)
            .await
            .expect("complete tick before routine admission")
    );
    assert_eq!(fixture.provider.request_count(), 0);
    admit_routine(&fixture.runtime, fixture.project, routine, scheduled_at).await;

    assert!(
        super::super::pipe::process_foreground_tick(&fixture.runtime, fixture.project,)
            .await
            .expect("dispatch newly admitted routine through foreground tick")
    );

    assert_eq!(fixture.provider.request_count(), 1);
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, Timestamp::now(), 16,)
            .await
            .expect("read pending routine wakes"),
        Vec::new()
    );
    fixture
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn pipe_waits_for_the_same_request_and_keeps_delegation_in_the_stream() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    std::fs::write(
        data.join("provider-routes.json"),
        r#"{"default_route":"foreground-test-route","routes":[{
            "id":"foreground-test-route","provider_id":"foreground-test-provider",
            "provider":"chat_completions","endpoint":"https://example.invalid","model":"test-model"
        }]}"#,
    )
    .unwrap();
    let assignment = || {
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({
                "to": "Checker", "text": "Check permissions", "wait_for_reply": true
            }),
        )
    };
    let resuming = Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new(vec![
        assignment(),
        text_turn("0755"),
        text_turn("Executable"),
        assignment(),
        text_turn("0644"),
        vec![Err(hull_runtime::ProviderError::Authentication)],
        assignment(),
        hull_runtime::testing::scripted_question(),
        assignment(),
        text_turn("0755"),
        hull_runtime::testing::scripted_question(),
        assignment(),
        text_turn("0755"),
        text_turn("Should be cancelled"),
    ])
    .with_gate_at_call(13, resuming.clone(), Arc::new(tokio::sync::Notify::new()));
    let fixture = foreground_fixture(data, provider).await;
    let runtime = &fixture.runtime;
    runtime
        .create_seat(
            fixture.project,
            SeatId::new(),
            "Checker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .register_host_project_context(data, fixture.project)
        .await
        .unwrap();
    let cancellation = tokio_util::sync::CancellationToken::new();
    let ask = || {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::run_pipe_prompt(runtime, fixture.project, data, "Ask Checker", &cancellation),
        )
    };
    let result = ask().await.unwrap().unwrap();
    assert_eq!(result["answer"], "Executable");
    let events = result["events"].as_array().unwrap();
    assert_eq!(events.len(), 4, "{events:?}");
    assert_eq!(events[1]["name"], "send_message");
    assert_eq!(events[2]["text"], "Executable");
    assert_eq!(fixture.provider.request_count(), 3);
    let failed = ask().await.unwrap().unwrap_err().to_string();
    assert!(failed.contains("sign-in"), "{failed}");
    let question = ask().await.unwrap().unwrap_err().to_string();
    assert!(question.contains("Inbox"), "{question}");
    let resumed_question = ask().await.unwrap().unwrap_err().to_string();
    assert!(resumed_question.contains("Inbox"), "{resumed_question}");
    let cancel = async {
        resuming.notified().await;
        cancellation.cancel();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(ask(), cancel)
    })
    .await
    .unwrap();
    assert!(result.unwrap().unwrap_err().to_string().contains("cancel"));
    assert_eq!(fixture.provider.request_count(), 14);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
