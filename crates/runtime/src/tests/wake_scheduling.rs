use super::*;

struct WakeRouteGateProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
    routes: Arc<Mutex<Vec<String>>>,
}

impl Provider for WakeRouteGateProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        let routes = self.routes.clone();
        let route = request.route().id.as_str().to_owned();
        Box::pin(async move {
            routes.lock().unwrap().push(route);
            started.notify_one();
            let events = stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn busy_wake_stays_pending_before_unavailable_route_uses_current_route() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let routes = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(WakeRouteGateProvider {
            started: started.clone(),
            release: release.clone(),
            routes: routes.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "failed-pending-wake-route".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;

    let first_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"wake routes v1"),
    );
    let mut removed_route = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&RouteId::from("scripted-route"))
        .unwrap()
        .clone();
    removed_route.id = RouteId::from("route-b");
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(RouteId::from("route-b"), removed_route);
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(first_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route"), RouteId::from("route-b")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let wake_id = create_due_wake(&runtime, project, seat).await;
    let wake = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap()
        .into_iter()
        .find(|wake| wake.id == wake_id)
        .unwrap();

    let blocker_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: blocker_task,
            title: "Hold the target seat during selection".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let blocker_runtime = runtime.clone();
    let blocker = tokio::spawn(async move {
        blocker_runtime
            .generate_with_seat_model_selection(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                blocker_task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Hold the active turn until released".into(),
                    }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the blocker generation should hold the seat");

    let busy_result = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            generate_command_id: CommandId::new(),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(first_source.clone()),
            effort: None,
            max_output_tokens: Some(32),
        })
        .await;
    assert!(matches!(
        busy_result,
        Err(RuntimeError::Store(StoreError::OwnerBusy))
    ));
    let still_pending = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap()
        .into_iter()
        .find(|pending| pending.id == wake_id)
        .unwrap();
    assert_eq!(still_pending.attempts, wake.attempts);

    let pending_target =
        SeatModelTarget::Explicit(SeatModelRoute::new("route-b", first_source.clone()).unwrap());
    let pending = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, pending_target.clone())
        .await
        .unwrap();
    assert_eq!(
        pending.selection.outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );
    let current_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"wake routes v2"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(current_source),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let dispatch = |wake: WakeIntent| WakeDispatchInput {
        project,
        wake,
        generate_command_id: CommandId::new(),
        route: None,
        route_source: None,
        effort: None,
        max_output_tokens: Some(32),
    };
    let busy_wake = runtime.dispatch_wake(dispatch(wake.clone())).await.unwrap();
    assert!(matches!(
        busy_wake,
        WakeDispatchOutcome::Unavailable {
            reason: WakeUnavailableReason::RouteUnavailable,
            ..
        }
    ));
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .outcome,
        Some(SeatModelSelectionOutcome::Pending)
    );

    release.notify_one();
    blocker.await.unwrap().unwrap();
    let unavailable_wake = runtime.dispatch_wake(dispatch(wake.clone())).await.unwrap();
    assert!(matches!(
        unavailable_wake,
        WakeDispatchOutcome::Unavailable {
            reason: WakeUnavailableReason::RouteUnavailable,
            ..
        }
    ));
    let failed = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(failed.selection.current, SeatModelTarget::HostDefault);
    assert_eq!(failed.selection.pending, Some(pending_target));
    assert_eq!(
        failed.selection.outcome,
        Some(SeatModelSelectionOutcome::Failed)
    );
    assert_eq!(routes.lock().unwrap().as_slice(), ["scripted-route"]);

    let fallback_runtime = runtime.clone();
    let fallback_input = dispatch(wake);
    let fallback =
        tokio::spawn(async move { fallback_runtime.dispatch_wake(fallback_input).await });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the wake should enter its current-route generation");
    assert_eq!(
        routes.lock().unwrap().as_slice(),
        ["scripted-route", "scripted-route"]
    );
    release.notify_one();
    assert!(matches!(
        fallback.await.unwrap().unwrap(),
        WakeDispatchOutcome::Dispatched { .. }
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn wake_uses_saved_seat_route_without_host_default_or_forwarded_route() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let routes = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(WakeRouteGateProvider {
            started: started.clone(),
            release: release.clone(),
            routes: routes.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "saved-route-wake-without-default".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;

    let source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"saved seat route without host default"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: None,
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source).unwrap()),
        )
        .await
        .unwrap();

    let wake_id = create_due_wake(&runtime, project, seat).await;
    let wake = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap()
        .into_iter()
        .find(|wake| wake.id == wake_id)
        .unwrap();

    let dispatch_runtime = runtime.clone();
    let dispatch = tokio::spawn(async move {
        dispatch_runtime
            .dispatch_wake(WakeDispatchInput {
                project,
                wake,
                generate_command_id: CommandId::new(),
                route: None,
                route_source: None,
                effort: None,
                max_output_tokens: Some(32),
            })
            .await
    });

    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the saved seat route should enter wake generation");
    assert_eq!(routes.lock().unwrap().as_slice(), ["scripted-route"]);
    release.notify_one();
    assert!(matches!(
        dispatch.await.unwrap().unwrap(),
        WakeDispatchOutcome::Dispatched { .. }
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn explicit_seat_route_with_stale_source_is_rejected_before_generation() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes.toml").unwrap(),
        ContentHash::sha256(b"captured route settings"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "stale-route-test".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    let seat = SeatId::new();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(
                SeatModelRoute::new("scripted-route", route_source.clone()).unwrap(),
            ),
        )
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes.toml").unwrap(),
                ContentHash::sha256(b"refreshed route settings"),
            )),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let wake = WakeIntent {
        id: WakeId::new(),
        project,
        task: TaskId::new(),
        target: seat,
        state: WakeState::Pending,
        attempts: 0,
        revision: 0,
        next_attempt_at: None,
        last_failure: None,
        stop_reason: None,
        continuation_context: None,
    };

    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            generate_command_id: CommandId::new(),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await
        .unwrap();

    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Unavailable {
            wake: unavailable,
            reason: WakeUnavailableReason::RouteUnavailable,
        } if unavailable == wake.id
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey checks durable wake backoff and delivery as one acceptance flow."
)]
async fn public_wake_backoff_is_durable_and_delivery_clears_pending_wake() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"wake backoff route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let source = SeatId::new();
    let target = SeatId::new();
    let source_item = QueueItemId::new();
    let successor_item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "wake-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, source).await;
    create_test_seat(&runtime, project, target).await;
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "wake target".into(),
                outcome: "A generated result".into(),
                done_condition: "The generated result is available".into(),
                first_obligation: source_item,
                owner: source,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let work_input = runtime
        .write_work_execution_input_artifact(
            project,
            task,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Continue the approved work.".into(),
                }],
            )],
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input: work_input,
        })
        .await
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let source_expiry =
        Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let source_holder = "f5b-wake-source".to_owned();
    let source_lease = runtime
        .acquire_owner(project, source, source_holder, source_expiry)
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.handoff(
                CommandId::new(),
                task,
                source_item,
                successor_item,
                source,
                target,
                source_lease.fence,
            )
        })
        .await
        .unwrap();

    let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
    let backoff = WakeBackoffPolicy {
        base_delay: chrono::Duration::minutes(5),
        max_delay: chrono::Duration::minutes(10),
        max_attempts: 3,
    };
    let retry_command = CommandId::new();
    let retry_at = match runtime
        .defer_wake_failure(
            retry_command,
            wake.clone(),
            WakeFailure::Transient,
            now,
            backoff,
        )
        .await
        .unwrap()
    {
        WakeRetryDecision::RetryAt(retry_at) => retry_at,
        WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
    };
    let due = runtime
        .pending_wakes_due(project, retry_at, 16)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].attempts, 1);
    assert_eq!(due[0].revision, 1);
    assert_eq!(due[0].last_failure, Some(WakeFailure::Transient));

    let backed_off_wake = runtime
        .wake_history(project, 16)
        .await
        .unwrap()
        .into_iter()
        .find(|pending| pending.id == wake.id)
        .unwrap();
    assert_eq!(backed_off_wake.next_attempt_at, Some(retry_at));
    assert!(matches!(
        runtime
            .dispatch_wake(WakeDispatchInput {
                project,
                wake: backed_off_wake.clone(),
                generate_command_id: CommandId::new(),
                route: Some(RouteId::from("scripted-route")),
                route_source: Some(route_source.clone()),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await,
        Ok(WakeDispatchOutcome::Unavailable {
            reason: WakeUnavailableReason::Backoff,
            ..
        })
    ));

    let mut stale_due_time = backed_off_wake;
    stale_due_time.next_attempt_at = None;
    assert!(matches!(
        runtime
            .dispatch_wake(WakeDispatchInput {
                project,
                wake: stale_due_time,
                generate_command_id: CommandId::new(),
                route: Some(RouteId::from("scripted-route")),
                route_source: Some(route_source),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await,
        Err(RuntimeError::Store(StoreError::WakeNotEligible))
    ));

    runtime.mark_wake_delivered(project, wake.id).await.unwrap();
    assert_eq!(
        runtime
            .pending_wakes_due(project, retry_at, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn exhausted_wake_stop_survives_runtime_reopen_and_is_excluded_from_due_work() {
    let root = tempfile::tempdir().unwrap();
    let fixture = make_wake_idle_fixture(root.path()).await;
    let stop_command = CommandId::new();
    let decision = fixture
        .runtime
        .defer_wake_failure(
            stop_command,
            fixture.wake.clone(),
            WakeFailure::Transient,
            fixture.now,
            WakeBackoffPolicy {
                base_delay: chrono::Duration::seconds(5),
                max_delay: chrono::Duration::seconds(30),
                max_attempts: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(decision, WakeRetryDecision::Stop);
    let history = fixture
        .runtime
        .wake_history(fixture.project, 16)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].state, WakeState::Stopped);
    assert_eq!(
        history[0].stop_reason,
        Some(WakeStopReason::AttemptsExhausted)
    );
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, fixture.now, 16)
            .await
            .unwrap()
            .len(),
        0
    );

    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(fixture.runtime);

    let reopened = test_runtime(root.path());
    assert_eq!(
        reopened
            .pending_wakes_due(fixture.project, fixture.now, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    let reopened_history = reopened.wake_history(fixture.project, 16).await.unwrap();
    assert_eq!(reopened_history, history);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct WakeIdleFixture {
    runtime: Runtime,
    project: ProjectId,
    target: SeatId,
    fence: OwnerFence,
    wake: WakeIntent,
    now: Timestamp,
    idle_evaluation_time: Timestamp,
    last_activity: Timestamp,
    source_revision: SourceRevision,
    policy: IdlePolicy,
}

async fn make_wake_idle_fixture(root: &Path) -> WakeIdleFixture {
    let runtime = test_runtime(root);
    let project = ProjectId::new();
    let task = TaskId::new();
    let source = SeatId::new();
    let target = SeatId::new();
    let source_item = QueueItemId::new();
    let successor_item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "wake-idle-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, source).await;
    create_test_seat(&runtime, project, target).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "wake idle target".into(),
            queue_item: source_item,
            owner: source,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let source_lease = runtime
        .acquire_owner(
            project,
            source,
            "wake-idle-source".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.handoff(
                CommandId::new(),
                task,
                source_item,
                successor_item,
                source,
                target,
                source_lease.fence,
            )
        })
        .await
        .unwrap();
    let target_lease = runtime
        .acquire_owner(
            project,
            target,
            "wake-idle-target".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
        )
        .await
        .unwrap();
    let target_fence = target_lease.fence;
    runtime
        .store_call(move |store| {
            store.close_queue_item(
                CommandId::new(),
                task,
                successor_item,
                target,
                QueueItemCloseReason::Completed,
                target_fence,
            )
        })
        .await
        .unwrap();

    let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("seat.toml").unwrap(),
        ContentHash::sha256(b"wake idle policy"),
    );
    let idle_evaluation_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1));
    let policy = IdlePolicy {
        enabled: true,
        idle_after: chrono::Duration::seconds(10),
    };
    WakeIdleFixture {
        runtime,
        project,
        target,
        fence: target_lease.fence,
        wake,
        now,
        idle_evaluation_time,
        last_activity: now,
        source_revision,
        policy,
    }
}

#[tokio::test]
async fn due_wake_blocks_idle_but_future_backoff_does_not() {
    let root = tempfile::tempdir().unwrap();
    let fixture = make_wake_idle_fixture(root.path()).await;
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision.clone(),
                fixture.idle_evaluation_time,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Awake,
        "a due wake must block dormancy"
    );

    let retry_at = match fixture
        .runtime
        .defer_wake_failure(
            CommandId::new(),
            fixture.wake,
            WakeFailure::Transient,
            fixture.idle_evaluation_time,
            WakeBackoffPolicy {
                base_delay: chrono::Duration::seconds(5),
                max_delay: chrono::Duration::seconds(30),
                max_attempts: 3,
            },
        )
        .await
        .unwrap()
    {
        WakeRetryDecision::RetryAt(retry_at) => retry_at,
        WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
    };
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, fixture.idle_evaluation_time, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision.clone(),
                fixture.idle_evaluation_time,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Dormant,
        "a future-backoff wake must not block dormancy"
    );
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, retry_at, 16)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision,
                retry_at,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Awake,
        "a retry due at its boundary must block dormancy again"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
