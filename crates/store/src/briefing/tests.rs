use super::*;
use crate::test_support::{add_project, add_seat};
use hull_core::{
    Actor, AwayIntervalId, AwayPolicyRevision, ContentHash, PresenceMode, ProjectId,
    ProjectRelativePath, Scope, SeatId, TaskId,
};
use rusqlite::params;

#[test]
fn large_unrelated_task_does_not_truncate_later_briefing_activity() {
    const LARGE_TITLE_BYTES: usize = 1024 * 1024 + 1;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("briefing-large-event.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    store
        .create_project(project, "large event test", "/project".as_ref())
        .unwrap();

    let owner = SeatId::new();
    store
        .create_seat_configured(hull_core::CreateSeatInput {
            project,
            seat: owner,
            name: "Briefing seat".into(),
            role: "Worker".into(),
            icon: Some("telescope".into()),
            role_prompt: None,
            actor: Actor::User,
            initial_model: None,
            checkout: None,
            first_brief: None,
        })
        .unwrap();
    let completed_task = create_work(&store, project, owner);
    let newer_completed_task = create_work(&store, project, owner);
    let interval = go_away(&store);
    complete_work(&store, completed_task, owner);
    let large_task = create_work(&store, project, owner);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE tasks SET title=?2 WHERE id=?1",
            params![large_task.to_string(), "x".repeat(LARGE_TITLE_BYTES)],
        )
        .unwrap();
    drop(connection);

    complete_work(&store, newer_completed_task, owner);

    let briefing = briefing(&store, project, interval);

    assert_eq!(briefing.items.len(), 2);
    assert_eq!(briefing.items[0].task, Some(newer_completed_task));
    assert_eq!(briefing.items[1].task, Some(completed_task));
    for item in &briefing.items {
        let seat = item.seat.as_ref().expect("recorded work actor");
        assert_eq!(seat.id, owner);
        assert_eq!(seat.name, "Briefing seat");
        assert_eq!(seat.icon.as_deref(), Some("telescope"));
        assert!(!seat.assigned);
    }
    assert!(
        (briefing.items[0].occurred_at, &briefing.items[0].id)
            > (briefing.items[1].occurred_at, &briefing.items[1].id)
    );
}

/// A Store with one project, one seat and one pending task.
fn seeded() -> (tempfile::TempDir, Store, ProjectId, SeatId, TaskId) {
    let (directory, store) = crate::test_support::open_store();
    let project = add_project(&store);
    let owner = add_seat(&store, project, "owner");
    let task = create_work(&store, project, owner);
    (directory, store, project, owner, task)
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> TaskId {
    let task = TaskId::new();
    store
        .create_work(crate::CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "briefing task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: Some("verified".to_owned()),
            owner,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Do the requested work.",
            )],
        })
        .unwrap();
    task
}

fn proof(path: &str) -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new(path).unwrap(),
        content_hash: ContentHash::sha256(path.as_bytes()),
        media_type: None,
    }
}

fn complete_work(store: &Store, task: TaskId, owner: SeatId) {
    store
        .complete_work_with_evidence(task, owner, vec![proof("proof/done.txt")])
        .unwrap();
}

fn go_away(store: &Store) -> AwayIntervalId {
    let interval = AwayIntervalId::new();
    set_interval_presence(
        store,
        interval,
        AwayPolicyRevision::FIRST,
        PresenceMode::Away,
    );
    interval
}

fn briefing(
    store: &Store,
    project: ProjectId,
    interval: AwayIntervalId,
) -> hull_core::AwayBriefingPage {
    store
        .away_briefing_page(hull_core::AwayBriefingPageInput {
            briefing: AwayBriefingInput {
                interval,
                authorized_projects: vec![project],
                include_host: false,
            },
            cursor: None,
        })
        .unwrap()
}

#[test]
fn completion_rejects_wrong_owner_and_repeated_completion_without_mutation() {
    let (_directory, store, project, owner, task) = seeded();
    let evidence = proof("proof/done.txt");
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.complete_work_with_evidence(task, SeatId::new(), vec![evidence.clone()]),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    store
        .complete_work_with_evidence(task, owner, vec![evidence.clone()])
        .unwrap();
    let completed = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.complete_work_with_evidence(task, owner, vec![evidence]),
        Err(StoreError::Work(crate::WorkErrorKind::TaskNotActive))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), completed);
}

#[test]
fn completed_work_keeps_all_linked_evidence_in_snapshot_and_briefing() {
    let (_directory, store, project, owner, task) = seeded();
    let interval = go_away(&store);
    // More references than the earlier count limit allowed.
    let mut evidence = (0..40)
        .map(|index| proof(&format!("proof/{index:03}.txt")))
        .collect::<Vec<_>>();
    evidence[0].media_type = Some("text/plain".to_owned());

    store
        .complete_work_with_evidence(task, owner, evidence.clone())
        .unwrap();

    let snapshot = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(snapshot.evidence.len(), evidence.len());
    let briefing = briefing(&store, project, interval);
    let completed = briefing
        .items
        .iter()
        .find(|entry| entry.kind == BriefingKind::WorkCompleted)
        .expect("completed task appears in briefing");
    assert_eq!(completed.task, Some(task));
    assert_eq!(completed.evidence, evidence);
    assert_eq!(completed.summary.as_deref(), Some("briefing task"));
    assert_eq!(completed.reason.as_deref(), Some("completed"));
    assert_eq!(completed.detail, None);
}

#[test]
fn completion_rejects_oversized_evidence_before_mutating_task() {
    let (_directory, store, project, owner, task) = seeded();
    let before = store.work_snapshot(project, task, 100).unwrap();
    let evidence = (0..2)
        .map(|index| ArtifactRef {
            path: ProjectRelativePath::new(format!("proof/{index}.txt")).unwrap(),
            content_hash: ContentHash::sha256(index.to_string().as_bytes()),
            media_type: Some("x".repeat(600_000)),
        })
        .collect();

    let result = store.complete_work_with_evidence(task, owner, evidence);

    assert!(matches!(
        result,
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    ));
    let after = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(after.state, crate::TaskState::Pending);
    assert!(after.evidence.is_empty());
    assert!(after.completion.is_none());
    assert_eq!(after, before);
}

#[test]
fn oversized_persisted_evidence_is_rejected_before_read_or_completion() {
    let (directory, store, project, owner, task) = seeded();
    let path = directory.path().join("store.sqlite3");
    let interval = go_away(&store);
    complete_work(&store, task, owner);

    let oversized_evidence = format!("[\"{}\"]", "x".repeat(MAX_WORK_EVIDENCE_BYTES + 1));
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE tasks SET evidence_json=?1 WHERE id=?2",
            params![oversized_evidence, task.to_string()],
        )
        .unwrap();

    assert!(matches!(
        store.work_snapshot(project, task, 50),
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    ));
    assert!(matches!(
        store.away_briefing_page(hull_core::AwayBriefingPageInput {
            briefing: AwayBriefingInput {
                interval,
                authorized_projects: vec![project],
                include_host: false,
            },
            cursor: None,
        }),
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    ));

    let pending_task = create_work(&store, project, owner);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE tasks SET evidence_json=?1 WHERE id=?2",
            params![oversized_evidence, pending_task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.complete_work_with_evidence(pending_task, owner, vec![proof("proof/done.txt")]),
        Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
    ));
    let state: String = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT state FROM tasks WHERE id=?1",
            [pending_task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "pending");
}

#[test]
fn returned_briefing_marks_truncated_blocker_and_keeps_its_interval_preview() {
    let (directory, store, project, owner, task) = seeded();
    let database = directory.path().join("store.sqlite3");
    let interval = go_away(&store);
    store
        .set_task_blocked(task, owner, Some("x".repeat(700)))
        .unwrap();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::new(2).unwrap(),
        PresenceMode::Present,
    );
    store.set_task_blocked(task, owner, None).unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let briefing = briefing(&store, project, interval);
    let item = briefing
        .items
        .iter()
        .find(|item| item.task == Some(task))
        .unwrap();
    let reason = item.reason.as_deref().unwrap();
    assert!(reason.starts_with(&"x".repeat(512)));
    assert!(reason.contains("see the seat transcript for the full text"));
    assert!(!reason.contains(&"x".repeat(513)));
}

#[test]
fn reopened_briefing_keeps_interval_start_blockers_and_excludes_later_ones() {
    let (directory, store, project, owner, task) = seeded();
    let later_task = create_work(&store, project, owner);
    let interval_task = create_work(&store, project, owner);
    store
        .set_task_blocked(interval_task, owner, Some("waiting during interval".into()))
        .unwrap();
    store
        .set_task_blocked(task, owner, Some("waiting".into()))
        .unwrap();
    store.set_task_blocked(task, owner, None).unwrap();
    store
        .set_task_blocked(task, owner, Some("waiting again".into()))
        .unwrap();
    let interval = go_away(&store);
    let briefing = briefing(&store, project, interval);
    assert_eq!(briefing.items.len(), 2);
    let carried = briefing
        .items
        .iter()
        .find(|item| item.task == Some(task))
        .unwrap();
    assert_eq!(carried.kind, BriefingKind::Waiting);
    assert_eq!(carried.id, format!("blocked/{interval}/{task}"));
    assert_eq!(carried.summary.as_deref(), Some("briefing task"));
    assert_eq!(carried.reason.as_deref(), Some("waiting again"));
    let assigned = carried.seat.as_ref().expect("current task assignee");
    assert_eq!(assigned.id, owner);
    assert_eq!(assigned.name, "owner");
    assert!(assigned.assigned);
    let carried_id = carried.id.clone();
    let carried_at = carried.occurred_at;

    store.set_task_blocked(interval_task, owner, None).unwrap();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::new(2).unwrap(),
        PresenceMode::Present,
    );
    store.set_task_blocked(task, owner, None).unwrap();
    store
        .set_task_blocked(later_task, owner, Some("blocked later".into()))
        .unwrap();
    drop(store);
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    let reopened = self::briefing(&store, project, interval);
    assert_eq!(reopened.items.len(), 1);
    assert_eq!(reopened.items[0].task, Some(task));
    assert_eq!(reopened.items[0].id, carried_id);
    assert_eq!(reopened.items[0].occurred_at, carried_at);
    assert_eq!(reopened.items[0].reason.as_deref(), Some("waiting again"));
    assert!(reopened.items[0].seat.is_none());
}

fn set_interval_presence(
    store: &Store,
    interval: AwayIntervalId,
    revision: AwayPolicyRevision,
    mode: PresenceMode,
) {
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: Actor::User,
            expected_revision: revision,
            mode,
            interval: Some(interval),
        })
        .unwrap();
}

#[test]
fn long_report_is_cut_between_lines() {
    let table = "| Region | Cases |\n| --- | --- |\n| North | 75 |";
    let intro = "a".repeat(512 - table.chars().count() - "\n\n| South | 2".len());
    let report = format!("{intro}\n\n{table}\n| South | 23 |");

    assert_eq!(
        super::report_preview(&report),
        format!("{intro}\n\n{table}\n\n…")
    );
}
