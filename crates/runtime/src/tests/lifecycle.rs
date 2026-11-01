use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey checks snapshot, human lease, lifecycle CAS, and stale/resumed owner behavior as one acceptance flow."
)]
async fn public_startup_snapshot_human_lease_and_idle_lifecycle_are_coherent() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "lifecycle-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let holder = "f5b-idle-test".to_owned();
    let owner = runtime
        .acquire_owner(project, seat, holder.clone(), expiry)
        .await
        .unwrap();
    let human_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(120));
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("seat.toml").unwrap(),
        ContentHash::sha256(b"idle policy"),
    );
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(HumanControlLease {
                project,
                seat,
                generation: owner.fence.generation,
                control_revision: 1,
                expires_at: human_expiry,
            }),
        )
        .await
        .unwrap();

    let last_activity = now;
    let idle_evaluation_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1));
    let policy = IdlePolicy {
        enabled: true,
        idle_after: chrono::Duration::seconds(10),
    };
    let blocked = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            owner.fence,
            source_revision.clone(),
            now,
            Some(last_activity),
            policy,
            100,
        )
        .await
        .unwrap();
    assert_eq!(blocked, IdleDecision::Awake);
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(snapshot.seats[0].state, SeatLifecycleState::Awake);
    assert!(snapshot.human_control_leases.iter().any(|lease| {
        lease.seat == seat && !lease.revoked && lease.expires_at == Some(human_expiry)
    }));

    runtime
        .set_human_control_lease(CommandId::new(), project, seat, 1, None)
        .await
        .unwrap();
    let unblocked = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            owner.fence,
            source_revision,
            idle_evaluation_time,
            Some(last_activity),
            policy,
            100,
        )
        .await
        .unwrap();
    assert_eq!(unblocked, IdleDecision::Dormant);
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(snapshot.seats[0].state, SeatLifecycleState::Dormant);
    assert!(
        snapshot
            .human_control_leases
            .iter()
            .any(|lease| { lease.seat == seat && lease.revoked && lease.expires_at.is_none() })
    );
    runtime
        .release_owner(project, owner.fence, holder)
        .await
        .unwrap();
    let after_release = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1));
    assert!(matches!(
        runtime.validate_owner(owner.fence, after_release).await,
        Err(RuntimeError::Store(StoreError::StaleFence))
    ));
    let resumed = runtime
        .acquire_owner(
            project,
            seat,
            "f5b-idle-resumed".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(2 * OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    assert_ne!(resumed.fence.generation, owner.fence.generation);
    runtime.validate_owner(resumed.fence, now).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reconcile_idle_rejects_a_released_owner_without_mutating_lifecycle() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "stale-idle-fence".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            "stale-idle-fence-test".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60)),
        )
        .await
        .unwrap();
    runtime
        .release_owner(project, lease.fence, "stale-idle-fence-test".into())
        .await
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1));

    let result = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            lease.fence,
            SourceRevision::new(
                ProjectRelativePath::new("seat.toml").unwrap(),
                ContentHash::sha256(b"stale idle policy"),
            ),
            now,
            Some(Timestamp::from_utc(
                now.as_utc() - chrono::Duration::hours(1),
            )),
            IdlePolicy {
                enabled: true,
                idle_after: chrono::Duration::seconds(1),
            },
            100,
        )
        .await;
    assert!(
        matches!(result, Err(RuntimeError::Store(StoreError::StaleFence))),
        "released owner should fail with StaleFence, got {result:?}"
    );
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(snapshot.seats.len(), 1, "created seat remains visible");
    assert_eq!(
        snapshot.seats[0].state,
        SeatLifecycleState::Awake,
        "stale fence must not change the creation-time lifecycle state"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reconcile_idle_rejects_a_released_owner_on_the_noop_path() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "stale-idle-noop-fence".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            "stale-idle-noop-fence-test".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60)),
        )
        .await
        .unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("seat.toml").unwrap(),
        ContentHash::sha256(b"stale idle no-op policy"),
    );
    let policy = IdlePolicy {
        enabled: false,
        idle_after: chrono::Duration::minutes(1),
    };
    assert_eq!(
        runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                lease.fence,
                source_revision.clone(),
                now,
                Some(now),
                policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Awake
    );
    let before = runtime.startup_snapshot(project, 100).await.unwrap();
    let previous_state = before.seats[0].state;
    let previous_revision = before.seats[0].revision;
    assert_eq!(previous_state, SeatLifecycleState::Awake);
    runtime
        .release_owner(project, lease.fence, "stale-idle-noop-fence-test".into())
        .await
        .unwrap();

    let result = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            lease.fence,
            source_revision,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1)),
            Some(now),
            policy,
            100,
        )
        .await;
    assert!(
        matches!(result, Err(RuntimeError::Store(StoreError::StaleFence))),
        "released owner must fail even when lifecycle reconciliation is a no-op: {result:?}"
    );
    let after = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(after.seats[0].state, previous_state);
    assert_eq!(after.seats[0].revision, previous_revision);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
