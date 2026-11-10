use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use hull_core::{
    CommandId, ContentHash, MissedRunPolicy, ProjectId, ProjectRelativePath, Recurrence, Scope,
    SeatId, SourceRevision, Timestamp, WakeId,
};
use hull_runtime::{
    HostProviderRouteSettings, HostProviderRoutes, ProviderRegistration, Runtime, RuntimeCommand,
    ShutdownMode, Store,
};
use hull_runtime::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest,
    ProviderStream, Route, RouteId,
};
use tokio::time::Duration;
use tokio_util::sync::CancellationToken;

struct ForegroundCountingProvider(Arc<AtomicUsize>);

impl Provider for ForegroundCountingProvider {
    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            let events = futures_util::stream::iter([
                Ok(ProviderEvent::TextDelta("hi".into())),
                Ok(ProviderEvent::Completed),
            ]);
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

struct ForegroundFixture {
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    host_routes: HostProviderRoutes,
    calls: Arc<AtomicUsize>,
}

async fn foreground_fixture(directory: &Path) -> ForegroundFixture {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let route_id = RouteId::from("foreground-test-route");
    let provider_id = ProviderId::from("foreground-test-provider");
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("provider-routes.json").expect("valid route source path"),
        ContentHash::sha256(b"foreground test route"),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let adapter: Arc<dyn Provider> = Arc::new(ForegroundCountingProvider(calls.clone()));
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
    let runtime = Runtime::new(
        Store::open(directory.join("hull.sqlite")).expect("open test Store"),
        directory.join("artifacts"),
        vec![route.clone()],
        vec![provider],
    )
    .expect("construct fake-provider Runtime");
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            route_source: Some(source_revision.clone()),
            configured_routes: vec![route_id.clone()],
            ..HostProviderRouteSettings::default()
        })
        .expect("set fake-provider route selection");
    let host_routes = HostProviderRoutes {
        routes: vec![route],
        providers: vec![ProviderRegistration {
            id: ProviderId::from("foreground-test-provider"),
            name: "foreground-test-provider".into(),
            adapter,
        }],
        default_route: Some(route_id),
        route_source: Some(source_revision.clone()),
        request_defaults: Vec::new(),
        route_summaries: Vec::new(),
    };
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Foreground routine wake test".into(),
            root: directory.to_path_buf(),
        })
        .await
        .expect("create project");
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".into(),
            role: "worker".into(),
        })
        .await
        .expect("create seat");

    ForegroundFixture {
        runtime,
        project,
        seat,
        host_routes,
        calls,
    }
}

async fn create_due_routine(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    scheduled_at: Timestamp,
    admission_at: Timestamp,
) -> WakeId {
    use hull_core::{PinnedRoutineWork, RoutineDefinition, RoutineId, RoutineRevision};

    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .expect("author routine input");
    let routine = RoutineId::new();
    runtime
        .create_routine(hull_runtime::CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).expect("valid project scope"),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply with hi".into(),
                    done_condition: "A short reply is recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff { at: scheduled_at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .expect("create one-off routine");
    let occurrence = runtime
        .prepare_scheduled_occurrence(project, routine, admission_at)
        .await
        .expect("prepare due routine occurrence")
        .expect("routine is due at the requested admission time");
    runtime
        .admit_scheduled_occurrence(project, occurrence)
        .await
        .expect("admit routine occurrence")
        .wake
        .expect("routine occurrence creates a wake")
}

#[tokio::test]
async fn routine_wakes_idle_seat() {
    let directory = tempfile::tempdir().expect("temporary foreground data directory");
    let fixture = foreground_fixture(directory.path()).await;
    let now = fixture.runtime.scheduler_now().expect("read Runtime time");
    let scheduled_at = Timestamp::from_utc(now.as_utc() - chrono::Duration::seconds(1));
    create_due_routine(
        &fixture.runtime,
        fixture.project,
        fixture.seat,
        scheduled_at,
        now,
    )
    .await;

    let mut retry_after = HashMap::new();
    super::pipe::process_foreground_tick(
        &fixture.runtime,
        fixture.project,
        &fixture.host_routes,
        &mut retry_after,
    )
    .await
    .expect("dispatch routine wake through foreground tick");

    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(
                fixture.project,
                fixture.runtime.scheduler_now().expect("read Runtime time"),
                16,
            )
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
async fn foreground_tick_dispatches_routine_that_becomes_due_after_an_empty_tick() {
    let directory = tempfile::tempdir().expect("temporary foreground data directory");
    let fixture = foreground_fixture(directory.path()).await;
    let mut retry_after = HashMap::new();

    assert!(
        !super::pipe::process_foreground_tick(
            &fixture.runtime,
            fixture.project,
            &fixture.host_routes,
            &mut retry_after,
        )
        .await
        .expect("complete initial idle-check tick")
    );

    let scheduled_at = fixture
        .runtime
        .scheduler_now()
        .expect("read Runtime time")
        .as_utc()
        + chrono::Duration::seconds(1);
    let scheduled_at = Timestamp::from_utc(scheduled_at);
    create_due_routine(
        &fixture.runtime,
        fixture.project,
        fixture.seat,
        scheduled_at,
        scheduled_at,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    assert!(
        super::pipe::process_foreground_tick(
            &fixture.runtime,
            fixture.project,
            &fixture.host_routes,
            &mut retry_after,
        )
        .await
        .expect("dispatch newly due routine through foreground tick")
    );

    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(
                fixture.project,
                fixture.runtime.scheduler_now().expect("read Runtime time"),
                16,
            )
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
async fn foreground_shutdown_signal_stops_the_wait_loop() {
    let keep_running =
        super::pipe::wait_for_foreground_tick_or_shutdown(std::future::ready(Ok(())))
            .await
            .expect("shutdown signal is handled");
    assert!(
        !keep_running,
        "shutdown wins without waiting for wake cooldown"
    );
}

#[tokio::test]
async fn foreground_route_load_failure_is_reported_before_lifecycle_startup() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    fs::write(directory.path().join("provider-routes.json"), "{")
        .expect("write malformed route configuration");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).expect("open test Store"),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime");

    let error = crate::run_foreground(
        &runtime,
        hull_core::ProjectId::new(),
        directory.path(),
        None,
    )
    .await
    .expect_err("malformed host routes must fail before lifecycle startup");
    assert!(error.to_string().starts_with("load host provider routes:"));

    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers after startup failure");
}
