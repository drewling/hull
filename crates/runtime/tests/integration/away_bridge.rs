use hull_core::{Actor, AwayIntervalId, PresenceMode, ProjectId, SeatId};
use hull_runtime::{Runtime, SetPresenceInput, ShutdownMode};
use tempfile::TempDir;

#[tokio::test]
async fn runtime_presence_and_briefing_preserve_the_returned_interval() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Briefing fixture".into(), std::env::temp_dir())
        .await
        .unwrap();

    let initial = runtime.away_policy().await.unwrap();
    assert_eq!(initial.mode, PresenceMode::Present);
    assert_eq!(initial.active_interval, None);

    let interval = AwayIntervalId::new();
    let away = SetPresenceInput {
        actor: Actor::Seat(SeatId::new()),
        expected_revision: initial.revision,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };
    runtime.set_presence(away).await.unwrap();

    let policy = runtime.away_policy().await.unwrap();
    assert_eq!(policy.mode, PresenceMode::Away);
    assert_eq!(policy.active_interval, Some(interval));

    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .await
        .unwrap();
    let returned = runtime.away_policy().await.unwrap();
    assert_eq!(returned.mode, PresenceMode::Present);
    assert_eq!(returned.active_interval, None);
    assert_eq!(returned.revision, policy.revision.next().unwrap());
    let briefing = runtime.away_briefing(interval).await.unwrap();
    assert_eq!(briefing.interval, interval);
    assert!(briefing.items.is_empty());

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
