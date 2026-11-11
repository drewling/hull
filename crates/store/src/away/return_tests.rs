use super::*;
use hull_core::CommandId;

fn change_presence(store: &Store, interval: AwayIntervalId, mode: PresenceMode) {
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: store.away_policy().unwrap().revision,
            mode,
            interval: Some(interval),
        })
        .unwrap();
}

#[test]
fn latest_returned_interval_survives_restart_and_new_active_interval() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("presence.sqlite3");
    let store = Store::open(&database).unwrap();
    assert!(store.latest_returned_away_interval().unwrap().is_none());
    let first = AwayIntervalId::new();
    change_presence(&store, first, PresenceMode::Away);
    assert!(store.latest_returned_away_interval().unwrap().is_none());
    change_presence(&store, first, PresenceMode::Present);
    let returned = store.latest_returned_away_interval().unwrap().unwrap();
    assert!(returned.ended.is_some());
    assert_eq!(
        store.latest_returned_away_interval().unwrap(),
        Some(returned.clone())
    );
    let next = AwayIntervalId::new();
    change_presence(&store, next, PresenceMode::Away);
    drop(store);

    let store = Store::open(&database).unwrap();
    assert_eq!(store.away_policy().unwrap().active_interval, Some(next));
    assert_eq!(
        store.latest_returned_away_interval().unwrap(),
        Some(returned)
    );
    change_presence(&store, next, PresenceMode::Present);
    let latest = store.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(latest.id, next);
    assert!(latest.ended.is_some());
}
