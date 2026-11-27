use hull_core::{
    Actor, AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, PresenceMode, SetPresenceInput,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[test]
fn briefing_rejects_empty_authorized_scope_without_changing_policy() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("briefing-authorization.sqlite3")).unwrap();
    let interval = AwayIntervalId::new();
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    let policy_before = store.away_policy().unwrap();
    assert!(matches!(
        store.away_briefing(AwayBriefingInput {
            interval,
            authorized_projects: Vec::new(),
            include_host: false,
        }),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
    assert_eq!(store.away_policy().unwrap(), policy_before);
}
