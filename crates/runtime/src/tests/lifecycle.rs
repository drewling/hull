use super::*;
use hull_core::Generation;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey checks snapshot, human lease, and idle lifecycle as one acceptance flow."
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
                generation: Generation::FIRST,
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
