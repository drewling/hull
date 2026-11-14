use hull_core::{
    Actor, AwayBriefingInput, AwayIntervalId, AwayPolicy, AwayPolicyRevision, BriefingKind,
    CommandId, PresenceMode, ProjectId, SeatId, SetPresenceInput, TaskId,
};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn create_project(store: &Store, root_parent: &std::path::Path, name: &str) -> ProjectId {
    let project = ProjectId::new();
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(CommandId::new(), project, name, &root)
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
        command_id: CommandId::new(),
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
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::PresenceNotAuthorized)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::RevisionConflict)
    ));

    let close = SetPresenceInput {
        command_id: CommandId::new(),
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
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
    let saved = reopened.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(saved, returned_interval);
    assert!(matches!(
        reopened.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
}

#[test]
fn returned_briefing_keeps_the_blocker_captured_at_interval_start() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("away-blocker.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = create_project(&store, directory.path(), "Blocked project");
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(CommandId::new(), project, task, "Work", owner)
        .unwrap();
    let other_project = create_project(&store, directory.path(), "Other project");
    let other_owner = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            other_project,
            other_owner,
            "Owner",
            "worker",
        )
        .unwrap();
    let other_task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            other_project,
            other_task,
            "Other work",
            other_owner,
        )
        .unwrap();
    store
        .set_task_blocked(
            CommandId::new(),
            other_task,
            other_owner,
            Some("private waiting".into()),
        )
        .unwrap();
    store
        .set_task_blocked(CommandId::new(), task, owner, Some("waiting".into()))
        .unwrap();
    let interval = AwayIntervalId::new();
    for (expected_revision, mode) in [(1, PresenceMode::Away), (2, PresenceMode::Present)] {
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(expected_revision).unwrap(),
                mode,
                interval: Some(interval),
            })
            .unwrap();
    }
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    let start = store
        .latest_returned_away_interval()
        .unwrap()
        .unwrap()
        .started_at;
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let briefing = reopened
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
    assert!(
        briefing
            .items
            .iter()
            .any(|entry| entry.kind == BriefingKind::Waiting
                && entry.task == Some(task)
                && entry.occurred_at == start
                && entry.reason.as_deref() == Some("waiting"))
    );
    assert!(
        briefing
            .items
            .iter()
            .all(|entry| entry.project == Some(project))
    );
    assert!(
        briefing
            .items
            .iter()
            .all(|entry| entry.task != Some(other_task))
    );
}

#[test]
fn away_mode_and_briefing_include_more_than_500_blocked_tasks() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("away.sqlite3")).unwrap();
    let project = create_project(&store, directory.path(), "Many blockers");
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    for _ in 0..501 {
        let task = TaskId::new();
        store
            .create_task(CommandId::new(), project, task, "Work", owner)
            .unwrap();
        store
            .set_task_blocked(CommandId::new(), task, owner, Some("Waiting".into()))
            .unwrap();
    }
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
    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
    assert_eq!(
        briefing
            .items
            .iter()
            .filter(|item| item.kind == BriefingKind::Waiting)
            .count(),
        501
    );
}

mod work_outcome_cancellation;
