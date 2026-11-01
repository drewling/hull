use super::*;
use hull_core::{Actor, AwayIntervalId, CommandId, PresenceMode, SetPresenceInput};

#[tokio::test]
async fn latest_returned_interval_remains_available_through_runtime() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite3")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();

    let first_interval = AwayIntervalId::new();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(first_interval),
        })
        .await
        .unwrap();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(first_interval),
        })
        .await
        .unwrap();

    let second_interval = AwayIntervalId::new();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(second_interval),
        })
        .await
        .unwrap();

    assert_eq!(
        runtime
            .latest_returned_away_interval()
            .await
            .unwrap()
            .map(|interval| interval.id),
        Some(first_interval)
    );
}
