use super::*;

#[tokio::test]
async fn explicit_seat_route_with_stale_source_is_rejected_before_wake_claim() {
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
    };

    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "stale-route-test".to_owned(),
            now: Timestamp::from_utc(chrono::Utc::now()),
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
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
    reason = "This public Runtime journey checks durable wake backoff, human-control gating, concurrent claim exclusion, and delivery as one acceptance flow."
)]
async fn public_wake_backoff_is_durable_and_human_control_gates_claim() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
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
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "wake target".into(),
            queue_item: source_item,
            owner: source,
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

    let now = Timestamp::from_utc(chrono::Utc::now());
    let target_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200));
    let target_holder = "f5b-wake-target".to_owned();
    let target_lease = runtime
        .acquire_owner(project, target, target_holder.clone(), target_expiry)
        .await
        .unwrap();
    let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
    let backoff = WakeBackoffPolicy {
        base_delay: chrono::Duration::seconds(5),
        max_delay: chrono::Duration::seconds(30),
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

    let control_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(600));
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            target,
            0,
            Some(HumanControlLease {
                project,
                seat: target,
                generation: target_lease.fence.generation,
                control_revision: 1,
                expires_at: control_expiry,
            }),
        )
        .await
        .unwrap();
    let claim_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(400));
    let claim_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(700));
    let claim_command = CommandId::new();
    assert!(matches!(
        runtime
            .claim_wake(
                claim_command,
                project,
                wake.id,
                "f5b-wake-delivery".into(),
                claim_time,
                claim_expiry,
            )
            .await,
        Err(RuntimeError::Store(StoreError::HumanControlActive))
    ));
    runtime
        .set_human_control_lease(CommandId::new(), project, target, 1, None)
        .await
        .unwrap();
    runtime
        .release_owner(project, target_lease.fence, target_holder)
        .await
        .unwrap();
    let (first_claim, second_claim) = tokio::join!(
        runtime.claim_wake(
            claim_command,
            project,
            wake.id,
            "f5b-wake-delivery-a".into(),
            claim_time,
            claim_expiry,
        ),
        runtime.claim_wake(
            CommandId::new(),
            project,
            wake.id,
            "f5b-wake-delivery-b".into(),
            claim_time,
            claim_expiry,
        ),
    );
    let claims = [first_claim, second_claim];
    let successful_claims = claims.iter().filter(|result| result.is_ok()).count();
    assert_eq!(
        successful_claims, 1,
        "one wake must have one occupant; results: {claims:?}"
    );
    assert!(claims.iter().any(|result| matches!(
        result,
        Err(RuntimeError::Store(StoreError::WakeAlreadyClaimed))
    )));
    runtime.mark_wake_delivered(project, wake.id).await.unwrap();
    assert_eq!(
        runtime
            .pending_wakes_due(project, claim_time, 16)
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
