use hull_core::{
    Actor, AwayIntervalId, AwayPolicyRevision, BriefingPageInput, CommandId, PresenceMode,
    ProjectId, SetPresenceInput,
};
use hull_store::{Store, StoreError};
use rusqlite::Connection;
use std::path::Path;
use tempfile::TempDir;

fn journal_counts(database: &Path) -> (i64, i64) {
    let connection = Connection::open(database).unwrap();
    let events = connection
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let receipts = connection
        .query_row("SELECT COUNT(*) FROM receipts", [], |row| row.get(0))
        .unwrap();
    (events, receipts)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public-surface test checks authorization failure, no mutation, and bounded page results together."
)]
fn public_briefing_rejects_empty_and_oversized_authorization_without_mutating_store() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("briefing-authorization.sqlite3");
    let store = Store::open(&database).unwrap();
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

    let before = journal_counts(&database);
    let policy_before = store.away_policy().unwrap();
    let empty = store.briefing_page(BriefingPageInput {
        interval,
        actor: Actor::User,
        authorized_projects: Vec::new(),
        cursor: None,
        limit: 1,
    });
    assert!(matches!(empty, Err(StoreError::LimitExceeded)));
    assert_eq!(journal_counts(&database), before);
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
    assert_eq!(journal_counts(&database), before);
    assert_eq!(store.away_policy().unwrap(), policy_before);
}
