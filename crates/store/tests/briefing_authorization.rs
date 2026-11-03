use hull_core::{
    Actor, AwayIntervalId, AwayPolicyRevision, BriefingPageInput, CommandId, PresenceMode,
    ProjectId, SetPresenceInput,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

#[test]
fn public_briefing_rejects_empty_and_oversized_authorization_without_mutating_store() {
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
    let empty = store.briefing_page(BriefingPageInput {
        interval,
        actor: Actor::User,
        authorized_projects: Vec::new(),
        cursor: None,
        limit: 1,
    });
    assert!(matches!(empty, Err(StoreError::LimitExceeded)));
    assert_eq!(store.away_policy().unwrap(), policy_before);

    for authorized_projects in [
        projects[..1].to_vec(),
        projects[..128].to_vec(),
        projects.clone(),
    ] {
        let page = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects,
                cursor: None,
                limit: 1,
            })
            .unwrap();
        assert_eq!(page.items, Vec::new());
    }

    let over_limit = store.briefing_page(BriefingPageInput {
        interval,
        actor: Actor::User,
        authorized_projects: (0..10_001).map(|_| ProjectId::new()).collect(),
        cursor: None,
        limit: 1,
    });
    assert!(matches!(over_limit, Err(StoreError::LimitExceeded)));
    assert_eq!(store.away_policy().unwrap(), policy_before);
}
