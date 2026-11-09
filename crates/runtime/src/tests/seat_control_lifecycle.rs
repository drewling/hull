use super::*;
use hull_core::{Actor, ControlHolderId, SeatControlOutcome};

#[tokio::test]
async fn acquired_control_keeps_seat_awake_until_handback() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "control-lifecycle-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;

    let holder = ControlHolderId::new();
    let request = CommandId::new();
    runtime
        .request_seat_control(request, project, seat, 0, Actor::User, holder)
        .await
        .unwrap();
    let acquisition = runtime
        .acquire_seat_control(
            CommandId::new(),
            request,
            project,
            seat,
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(acquisition.outcome, SeatControlOutcome::Acquired);

    let now = Timestamp::from_utc(chrono::Utc::now());
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("seat.toml").unwrap(),
        ContentHash::sha256(b"idle policy"),
    );
    let policy = lifecycle::IdlePolicy {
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
            Some(now),
            policy,
            100,
        )
        .await
        .unwrap();
    assert_eq!(blocked, lifecycle::IdleDecision::Awake);

    runtime
        .handback_seat_control(
            CommandId::new(),
            project,
            seat,
            request,
            acquisition.control_revision,
            holder,
            Actor::User,
        )
        .await
        .unwrap();
    let dormant = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            source_revision,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(1)),
            Some(now),
            policy,
            100,
        )
        .await
        .unwrap();
    assert_eq!(dormant, lifecycle::IdleDecision::Dormant);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
