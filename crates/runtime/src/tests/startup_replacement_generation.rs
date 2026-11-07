use super::*;

struct RunningAttemptFixture {
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
    owner: OwnerFence,
}

async fn create_running_attempt_fixture(
    runtime: &Runtime,
    lease_duration: chrono::Duration,
) -> RunningAttemptFixture {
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
            name: "owner-recovery-test".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "owner recovery task".into(),
            queue_item,
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            format!("hull-runtime:pid:{}:{run}", std::process::id()),
            Timestamp::from_utc(now.as_utc() + lease_duration),
        )
        .await
        .unwrap();
    let owner = lease.fence;
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        owner,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, owner)?;
            Ok(())
        })
        .await
        .unwrap();
    RunningAttemptFixture {
        project,
        seat,
        task,
        run,
        attempt,
        owner,
    }
}

#[tokio::test]
async fn startup_recovery_waits_for_same_project_patch_admission() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "patch-admission-test".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();

    // Model patch B holding admission from batch preparation through installation while startup A
    // arrives. Recovery must wait, rather than inspecting and rolling back B's prepared batch.
    let patch_admission = runtime.project_write_admission_gate(project).await;
    let recovery_runtime = runtime.clone();
    let mut recovery =
        tokio::spawn(async move { recovery_runtime.reconcile_startup(project, 100).await });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut recovery)
            .await
            .is_err()
    );
    drop(patch_admission);
    assert!(recovery.await.unwrap().is_ok());
}

#[tokio::test]
async fn stale_project_write_admission_gates_are_pruned() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let first_project = ProjectId::new();
    let next_project = ProjectId::new();

    drop(runtime.project_write_admission_gate(first_project).await);
    let _next_gate = runtime.project_write_admission_gate(next_project).await;

    assert_eq!(
        runtime
            .inner
            .project_write_admission_gates
            .lock()
            .await
            .len(),
        1
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn startup_recovery_replaces_expired_owner_generation_before_interrupting_run() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let RunningAttemptFixture {
        project,
        seat,
        task,
        run,
        attempt,
        owner,
    } = create_running_attempt_fixture(&runtime, chrono::Duration::seconds(OWNER_LEASE_SECONDS))
        .await;

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Model a process that disappeared without releasing its owner lease. Reopening Runtime must
    // acquire a replacement generation through the real startup recovery path before it can
    // interrupt the persisted attempt.
    super::expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);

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
    assert_eq!(recovered_run.context.owner, owner);
    assert_eq!(recovered_attempt.owner, owner.seat);
    let replacement_owner = snapshot
        .owners
        .iter()
        .find(|owner| owner.fence.seat == seat)
        .expect("startup recovery must retain its replacement owner generation");
    assert!(
        replacement_owner.fence.generation > owner.generation,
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
async fn startup_recovery_reports_and_resumes_bounded_effect_pages() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let RunningAttemptFixture {
        project,
        seat,
        run,
        attempt,
        owner,
        ..
    } = create_running_attempt_fixture(&runtime, chrono::Duration::seconds(OWNER_LEASE_SECONDS))
        .await;
    let effects = [EffectId::new(), EffectId::new()];
    let expected_effects = effects.iter().map(ToString::to_string).collect::<Vec<_>>();
    runtime
        .store_call(move |store| {
            for effect in effects {
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect,
                    ToolCallId::new(),
                    "fixture.tool",
                    ContentHash::sha256(b"fixture arguments"),
                    owner,
                )?;
                store.mark_effect_dispatched(CommandId::new(), effect, owner)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    super::expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);

    let runtime = test_runtime(root.path());
    assert!(matches!(
        runtime.reconcile_startup(project, 1).await,
        Err(RuntimeError::StartupReconciliationIncomplete {
            scanned: 1,
            remaining: 1,
        })
    ));
    let first_page_events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        first_page_events
            .events
            .iter()
            .filter(|event| matches!(&event.event, hull_core::DomainEvent::EffectSettled { .. }))
            .count(),
        1
    );
    assert_eq!(
        runtime
            .startup_snapshot(project, 10)
            .await
            .unwrap()
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap()
            .state,
        RunState::Running,
        "recovery must not interrupt the run while another effect page remains"
    );

    runtime.reconcile_startup(project, 1).await.unwrap();
    let completed = runtime
        .startup_snapshot(project, 10)
        .await
        .unwrap()
        .runs
        .into_iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(completed.state, RunState::Interrupted);
    let mut settled_effects = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events
        .iter()
        .filter_map(|event| match &event.event {
            hull_core::DomainEvent::EffectSettled { effect, .. } => Some(effect.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut expected_effects = expected_effects;
    settled_effects.sort();
    expected_effects.sort();
    assert_eq!(
        settled_effects, expected_effects,
        "resuming must settle each dispatched effect exactly once"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn startup_leaves_a_running_attempt_with_a_live_owner_untouched() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let RunningAttemptFixture {
        project,
        seat,
        run,
        attempt,
        owner,
        ..
    } = create_running_attempt_fixture(&runtime, chrono::Duration::days(1)).await;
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
    assert_eq!(recovered_attempt.owner, owner.seat);
    let live_owner = snapshot
        .owners
        .iter()
        .find(|owner| owner.fence.seat == seat)
        .unwrap();
    assert_eq!(live_owner.fence, owner);
    assert!(live_owner.expires_at.as_utc() > chrono::Utc::now());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
