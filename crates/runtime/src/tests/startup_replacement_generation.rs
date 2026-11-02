use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn startup_recovery_replaces_expired_owner_generation_before_interrupting_run() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "interrupted-recovery".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "interrupted recovery".into(),
            queue_item,
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();

    drop(operation);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Model a process that disappeared without releasing its owner lease. Reopening Runtime must
    // acquire a replacement generation through the real startup recovery path before it can
    // interrupt the persisted attempt.
    let database = Connection::open(root.path().join("store.sqlite")).unwrap();
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            params![expired_at, seat.to_string()],
        )
        .unwrap();
    assert_eq!(database.changes(), 1, "the original lease must be expired");
    drop(database);

    let runtime = test_runtime(root.path());
    runtime.reconcile_startup(project, 100).await.unwrap();
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let recovered_run = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(recovered_run.state, RunState::Interrupted);
    let recovered_attempt = snapshot
        .attempts
        .iter()
        .find(|record| record.run == run && record.attempt == attempt)
        .unwrap();
    assert_eq!(recovered_attempt.state, AttemptState::Interrupted);
    assert_eq!(recovered_run.context.owner, lease.fence);
    assert_eq!(recovered_attempt.owner, lease.fence);
    let replacement_owner = snapshot
        .owners
        .iter()
        .find(|owner| owner.fence.seat == seat)
        .expect("startup recovery must retain its replacement owner generation");
    assert!(
        replacement_owner.fence.generation > lease.fence.generation,
        "recovery must use a newer owner generation than the interrupted run"
    );
    let fresh = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "fresh work after recovery",
            Some(32),
        ))
        .await;
    assert!(
        fresh.is_ok(),
        "recovery must not leave a stale owner lease: {fresh:?}"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn startup_leaves_a_running_attempt_with_a_live_owner_untouched() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "live-owner-recovery".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "live owner task".into(),
            queue_item,
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::days(1)),
        )
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    drop(operation);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let runtime = test_runtime(root.path());
    assert!(matches!(
        runtime.reconcile_startup(project, 100).await,
        Err(RuntimeError::StartupReconciliationRequired)
    ));
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let recovered_run = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(recovered_run.state, RunState::Running);
    let recovered_attempt = snapshot
        .attempts
        .iter()
        .find(|record| record.run == run && record.attempt == attempt)
        .unwrap();
    assert_eq!(recovered_attempt.state, AttemptState::Running);
    assert_eq!(recovered_attempt.owner, lease.fence);
    let live_owner = snapshot
        .owners
        .iter()
        .find(|owner| owner.fence.seat == seat)
        .unwrap();
    assert_eq!(live_owner.fence, lease.fence);
    assert!(live_owner.expires_at.as_utc() > chrono::Utc::now());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
