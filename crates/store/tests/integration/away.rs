use hull_core::{
    Actor, AwayIntervalId, AwayPolicy, AwayPolicyRevision, PresenceMode, ProjectId,
    SetPresenceInput,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn create_project(store: &Store, root_parent: &std::path::Path, name: &str) -> ProjectId {
    let project = ProjectId::new();
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(project, name, &root)
        .expect("public Store project creation succeeds");
    project
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The integration test follows public presence revisioning through durable reopen behavior."
)]
fn public_store_presence_is_revisioned_and_durable() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("away.sqlite3");
    let store = Store::open(&database).unwrap();
    let initial = store.away_policy().unwrap();
    assert_eq!(initial, AwayPolicy::default());
    let interval = AwayIntervalId::new();
    let start = SetPresenceInput {
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::FIRST,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };

    store.set_presence(start).unwrap();
    assert_eq!(store.away_policy().unwrap().revision.get(), 2);
    assert_eq!(store.away_policy().unwrap().active_interval, Some(interval));

    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        }),
        Err(StoreError::Command(hull_store::CommandErrorKind::Conflict(
            _
        )))
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::Command(hull_store::CommandErrorKind::Conflict(
            "presence changes require the user actor"
        )))
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));

    let close = SetPresenceInput {
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::new(2).unwrap(),
        mode: PresenceMode::Present,
        interval: Some(interval),
    };
    store.set_presence(close).unwrap();
    assert_eq!(store.away_policy().unwrap().mode, PresenceMode::Present);
    assert_eq!(store.away_policy().unwrap().revision.get(), 3);
    let returned_interval = store.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(returned_interval.id, interval);
    assert_eq!(returned_interval.policy_revision.get(), 2);
    assert_eq!(
        returned_interval
            .ended
            .as_ref()
            .unwrap()
            .policy_revision
            .get(),
        3
    );
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::Command(hull_store::CommandErrorKind::Conflict(
            _
        )))
    ));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
    let saved = reopened.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(saved, returned_interval);
    assert!(matches!(
        reopened.set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        }),
        Err(StoreError::Command(hull_store::CommandErrorKind::Conflict(
            _
        )))
    ));
}

mod work_outcome_cancellation;
