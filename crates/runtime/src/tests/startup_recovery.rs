use super::*;

fn seed_completed_recovery_history(
    database: &Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    owner: OwnerFence,
    count: usize,
) {
    let scope = Scope::new(project, None, None).unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"recovery history fixture"),
    );
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: source_revision.clone(),
        credential_ref: None,
    };
    // These immutable completed runs and attempts only cross the recovery scan limit. Seed them
    // after closing Store so the test avoids tens of thousands of unrelated writer transactions.
    let mut connection = Connection::open(database).unwrap();
    let transaction = connection.transaction().unwrap();
    {
        let mut runs = transaction
            .prepare(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                 VALUES(?1,?2,?3,?4,'completed',?5,?6)",
            )
            .unwrap();
        let mut attempts = transaction
            .prepare(
                "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                 VALUES(?1,?2,'completed',?3,?4,?5)",
            )
            .unwrap();
        for _ in 0..count {
            let run = RunId::new();
            let attempt = AttemptId::new();
            let context = RunContext::new(run, task, scope, owner, vec![source_revision.clone()]);
            runs.execute(params![
                run.to_string(),
                project.to_string(),
                task.to_string(),
                serde_json::to_string(&context).unwrap(),
                seat.to_string(),
                i64::try_from(owner.generation.get()).unwrap(),
            ])
            .unwrap();
            attempts
                .execute(params![
                    run.to_string(),
                    attempt.to_string(),
                    serde_json::to_string(&route).unwrap(),
                    seat.to_string(),
                    i64::try_from(owner.generation.get()).unwrap(),
                ])
                .unwrap();
        }
    }
    transaction.commit().unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn startup_recovery_scans_large_history_and_interrupts_stale_attempt() {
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
            Timestamp::from_utc(now.as_utc() + chrono::Duration::days(1)),
        )
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    seed_completed_recovery_history(
        &root.path().join("store.sqlite"),
        project,
        seat,
        task,
        lease.fence,
        10_001,
    );
    let runtime = test_runtime(root.path());
    runtime.reconcile_startup(project, 100).await.unwrap();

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
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    // The test seeds a stale attempt, so expire its fixture owner before restart recovery.
    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);
    let runtime = test_runtime(root.path());
    runtime.reconcile_startup(project, 100).await.unwrap();
    let snapshot = runtime
        .store_call(move |store| store.recovery_snapshot(project))
        .await
        .unwrap();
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
    runtime
        .acquire_owner(
            project,
            seat,
            "after-large-history-recovery".into(),
            Timestamp::from_utc(
                chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
            ),
        )
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
