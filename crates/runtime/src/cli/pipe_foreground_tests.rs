use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    HostProviderRouteSettings, HostProviderRoutes, ProviderRegistration, Runtime, RuntimeCommand,
    ShutdownMode, Store,
};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, MissedRunPolicy,
    ProjectId, ProjectRelativePath, QueueItemId, Recurrence, RunContext, RunId, RunState, Scope,
    SeatId, SeatLifecycleState, SourceRevision, TaskId, Timestamp, WakeId,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
    ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use tokio::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

struct ForegroundCountingProvider(Arc<AtomicUsize>);

impl Provider for ForegroundCountingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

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
    source_revision: SourceRevision,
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
    let capabilities: BTreeSet<_> = [Capability::Streaming].into_iter().collect();
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: capabilities.into(),
        },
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
            root: Some(directory.to_path_buf()),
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
        source_revision,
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
        .create_routine(crate::CreateRoutineInput {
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
        .occurrence
        .wake
        .expect("routine occurrence creates a wake")
}

async fn seed_lifecycle(
    fixture: &ForegroundFixture,
    idle_after: chrono::Duration,
) -> crate::lifecycle::IdleDecision {
    let now = fixture.runtime.scheduler_now().expect("read Runtime time");
    let holder = "foreground-idle-test-seed";
    let lease = fixture
        .runtime
        .acquire_owner(
            fixture.project,
            fixture.seat,
            holder.into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1)),
        )
        .await
        .expect("acquire lifecycle seed lease");
    let decision = fixture
        .runtime
        .reconcile_seat_idle(
            CommandId::new(),
            fixture.project,
            fixture.seat,
            lease.fence,
            fixture.source_revision.clone(),
            now,
            Some(now),
            crate::lifecycle::IdlePolicy {
                enabled: true,
                idle_after,
            },
            16,
        )
        .await
        .expect("seed lifecycle state");
    fixture
        .runtime
        .release_owner(fixture.project, lease.fence, holder.into())
        .await
        .expect("release lifecycle seed lease");
    decision
}

#[tokio::test]
async fn routine_wakes_dormant_seat() {
    let directory = tempfile::tempdir().expect("temporary foreground data directory");
    let fixture = foreground_fixture(directory.path()).await;
    assert_eq!(
        seed_lifecycle(&fixture, chrono::Duration::zero()).await,
        crate::lifecycle::IdleDecision::Dormant
    );

    let before = fixture
        .runtime
        .seat_view_snapshot(fixture.project, 16)
        .await
        .expect("read dormant seat");
    assert_eq!(
        before
            .seats
            .iter()
            .find(|seat| seat.seat == fixture.seat)
            .expect("routine target is present")
            .lifecycle,
        hull_core::ViewAvailability::Available(SeatLifecycleState::Dormant)
    );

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
        "foreground-dormant-routine-test",
        &fixture.source_revision,
        crate::lifecycle::IdlePolicy {
            enabled: true,
            idle_after: chrono::Duration::minutes(5),
        },
        &mut retry_after,
    )
    .await
    .expect("dispatch routine wake through foreground tick");

    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    let after = fixture
        .runtime
        .seat_view_snapshot(fixture.project, 16)
        .await
        .expect("read awakened seat");
    let lifecycle = &after
        .seats
        .iter()
        .find(|seat| seat.seat == fixture.seat)
        .expect("routine target remains present")
        .lifecycle;
    assert!(matches!(
        lifecycle,
        hull_core::ViewAvailability::Available(SeatLifecycleState::Awake)
            | hull_core::ViewAvailability::Available(SeatLifecycleState::IdlePending)
    ));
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
async fn foreground_tick_dispatches_routine_that_becomes_due_after_idle_check() {
    let directory = tempfile::tempdir().expect("temporary foreground data directory");
    let fixture = foreground_fixture(directory.path()).await;
    seed_lifecycle(&fixture, chrono::Duration::minutes(5)).await;
    let idle_policy = crate::lifecycle::IdlePolicy {
        enabled: true,
        idle_after: chrono::Duration::minutes(5),
    };
    let mut retry_after = HashMap::new();

    assert!(
        !super::pipe::process_foreground_tick(
            &fixture.runtime,
            fixture.project,
            &fixture.host_routes,
            "foreground-due-test",
            &fixture.source_revision,
            idle_policy,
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
            "foreground-due-test",
            &fixture.source_revision,
            idle_policy,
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

struct AbandonedForeground {
    runtime: Runtime,
    project: ProjectId,
    run: RunId,
    attempt: AttemptId,
}

async fn create_abandoned_foreground(directory: &Path) -> AbandonedForeground {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let runtime = Runtime::new(
        Store::open(directory.join("hull.sqlite")).expect("open test Store"),
        directory.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime without providers");

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Foreground recovery fixture".into(),
            root: Some(directory.to_path_buf()),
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
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Recover abandoned foreground work".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .expect("create task");

    seed_running_attempt(&runtime, project, seat, task, run, attempt).await;
    expire_owner_lease(directory, seat);

    AbandonedForeground {
        runtime,
        project,
        run,
        attempt,
    }
}

async fn seed_running_attempt(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
) {
    let now = Timestamp::now();
    let holder = format!("foreground-recovery-{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1)),
        )
        .await
        .expect("acquire initial run owner");
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("route.toml").expect("valid route path"),
        ContentHash::sha256(b"synthetic route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).expect("valid project scope"),
        lease.fence,
        vec![source_revision.clone()],
    );
    let route = AttemptRouteSnapshot {
        provider: "synthetic-provider".into(),
        route: "synthetic-route".into(),
        model: "not-dispatched".into(),
        source_revision,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route, lease.fence)?;
            Ok(())
        })
        .await
        .expect("seed persisted running state without submitting Generate");
}

fn expire_owner_lease(directory: &Path, seat: SeatId) {
    // A killed foreground process leaves its owner row behind until the lease expires.
    let database = rusqlite::Connection::open(directory.join("hull.sqlite"))
        .expect("open the isolated test Store database");
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    let updated = database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            rusqlite::params![expired_at, seat.to_string()],
        )
        .expect("expire the simulated crashed owner's lease");
    assert_eq!(
        updated, 1,
        "the running attempt must retain its owner lease"
    );
}

#[tokio::test]
async fn foreground_wake_backoff_skips_only_claimed_work_and_does_not_block_shutdown() {
    let now = Instant::now();
    let claimed_wake = WakeId::new();
    let other_wake = WakeId::new();
    let retry_after = HashMap::from([(claimed_wake, now + Duration::from_secs(30))]);

    let due_wakes = [claimed_wake, other_wake];
    let dispatchable: Vec<_> = due_wakes
        .into_iter()
        .filter(|wake| !super::pipe::wake_is_in_retry_backoff(&retry_after, *wake, now))
        .collect();
    assert_eq!(dispatchable, [other_wake]);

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
async fn foreground_route_load_failure_is_reported_before_startup_reconciliation() {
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

    let error = crate::cli::run_foreground(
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

#[tokio::test]
async fn foreground_startup_interrupts_an_expired_owner_attempt_without_provider_dispatch() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let fixture = create_abandoned_foreground(directory.path()).await;
    let project = fixture.project;
    let run = fixture.run;
    let attempt = fixture.attempt;
    let runtime = fixture.runtime;
    let foreground_runtime = runtime.clone();
    let data_dir = directory.path().to_path_buf();
    let mut foreground = tokio::spawn(async move {
        crate::cli::run_foreground(&foreground_runtime, project, &data_dir, None).await
    });
    let recovered =
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = runtime
                    .startup_snapshot(project, 100)
                    .await
                    .expect("read recovery snapshot");
                if snapshot.runs.iter().any(|record| {
                    record.context.run == run && record.state == RunState::Interrupted
                }) {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("foreground startup should reconcile the abandoned run");

    assert!(recovered.attempts.iter().any(|record| {
        record.run == run && record.attempt == attempt && record.state == AttemptState::Interrupted
    }));
    assert_eq!(recovered.unsettled_effects, Vec::new());
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut foreground)
            .await
            .is_err(),
        "hull run should remain active after startup recovery"
    );
    foreground.abort();
    let _ = foreground.await;
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime after stopping foreground task");
}
