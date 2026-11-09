use hull_core::{
    Actor, AwayBriefingInput, AwayIntervalId, AwayPolicyRevision, CommandId, PresenceMode,
    ProjectId, SetPresenceInput,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[test]
fn public_briefing_accepts_large_authorization_and_rejects_empty_scope_without_mutating_store() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("briefing-authorization.sqlite3")).unwrap();
    let projects: Vec<_> = (0..129)
        .map(|index| {
            let project = ProjectId::new();
            store
                .create_project(CommandId::new(), project, &format!("project-{index}"))
                .unwrap();
            project
        })
        .collect();
    let interval = AwayIntervalId::new();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();

    let policy_before = store.away_policy().unwrap();
    let empty = store.away_briefing(AwayBriefingInput {
        interval,
        actor: Actor::User,
        authorized_projects: Vec::new(),
    });
    assert!(matches!(empty, Err(StoreError::LimitExceeded)));
    assert_eq!(store.away_policy().unwrap(), policy_before);

    for authorized_projects in [
        projects[..1].to_vec(),
        projects[..128].to_vec(),
        projects.clone(),
    ] {
        let briefing = store
            .away_briefing(AwayBriefingInput {
                interval,
                actor: Actor::User,
                authorized_projects,
            })
            .unwrap();
        assert_eq!(briefing.items, Vec::new());
    }

    let large_scope = store.away_briefing(AwayBriefingInput {
        interval,
        actor: Actor::User,
        authorized_projects: (0..10_001).map(|_| ProjectId::new()).collect(),
    });
    assert_eq!(large_scope.unwrap().items, Vec::new());
    assert_eq!(store.away_policy().unwrap(), policy_before);
}
