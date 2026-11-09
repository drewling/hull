use super::*;
use hull_core::{
    AwayIntervalId, AwayPolicyRevision, CommandId, ContentHash, PresenceMode, ProjectId,
    ProjectRelativePath, QueueItemCloseReason, QueueItemId, Scope, SeatId, TaskId,
};

fn ensure_test_seat(store: &Store, project: ProjectId, seat: SeatId) {
    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    if !snapshot.seats.iter().any(|record| record.seat == seat) {
        store
            .create_seat(CommandId::new(), project, seat, "Briefing seat", "Worker")
            .unwrap();
    }
}

#[test]
fn oversized_event_returns_newest_first_folded_prefix_and_explicit_incomplete_scope() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("briefing-oversized-event.sqlite3");
    let store = Store::open(&path).unwrap();
    let mut projects = [ProjectId::new(), ProjectId::new()];
    projects.sort_unstable();
    let [blocked_project, unscanned_project] = projects;
    for project in projects {
        store
            .create_project(CommandId::new(), project, "overflow test")
            .unwrap();
    }

    let owner = SeatId::new();
    ensure_test_seat(&store, blocked_project, owner);
    let (completed_task, completed_item) = create_work(&store, blocked_project, owner);
    let (newer_completed_task, newer_completed_item) = create_work(&store, blocked_project, owner);
    let interval = AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    complete_work(&store, completed_task, completed_item, owner);
    complete_work(&store, newer_completed_task, newer_completed_item, owner);
    let _later_work = create_work(&store, blocked_project, owner);

    let oversized_bytes = MAX_EVENT_PAYLOAD_BYTES + 1;
    let oversized_payload = format!("\"{}\"", "x".repeat(oversized_bytes - 2));
    let connection = rusqlite::Connection::open(&path).unwrap();
    let blocked_cursor: i64 = connection
        .query_row(
            "SELECT cursor FROM events WHERE project_id=?1 ORDER BY cursor DESC LIMIT 1",
            [blocked_project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute_batch("PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    connection
        .execute(
            "UPDATE events SET payload=?1 WHERE project_id=?2 AND cursor=?3",
            params![
                oversized_payload,
                blocked_project.to_string(),
                blocked_cursor
            ],
        )
        .unwrap();
    drop(connection);

    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: projects.to_vec(),
        })
        .unwrap();

    assert!(page.items.iter().any(|item| {
        item.kind == BriefingKind::WorkCompleted && item.task == Some(completed_task)
    }));
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].task, Some(newer_completed_task));
    assert_eq!(page.items[1].task, Some(completed_task));
    assert!(page.items[0].cursor > page.items[1].cursor);
    let encoded = serde_json::to_value(&page).unwrap();
    assert!(encoded["next"].is_null());
    assert_eq!(
        encoded["incomplete"]["blocked_project"],
        blocked_project.to_string()
    );
    assert_eq!(encoded["incomplete"]["payload_bytes"], oversized_bytes);
    let incomplete = page
        .incomplete
        .expect("oversized event marks the scan incomplete");
    assert_eq!(incomplete.blocked_project, blocked_project);
    assert_eq!(
        incomplete.blocked_cursor.get(),
        u64::try_from(blocked_cursor).unwrap()
    );
    assert_eq!(incomplete.payload_bytes, oversized_bytes);
    assert_eq!(incomplete.payload_limit_bytes, MAX_EVENT_PAYLOAD_BYTES);
    assert!(
        incomplete
            .blocker_project_scanned_through
            .is_some_and(|cursor| { cursor < incomplete.blocked_cursor })
    );
    assert_eq!(incomplete.fully_scanned_projects, Vec::<ProjectId>::new());
    assert_eq!(
        incomplete.projects_not_fully_scanned,
        vec![blocked_project, unscanned_project]
    );
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "briefing task",
            item,
            owner,
        )
        .unwrap();
    (task, item)
}

fn complete_work(store: &Store, task: TaskId, item: QueueItemId, owner: SeatId) {
    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
        )
        .unwrap();
}

#[test]
fn briefing_includes_pre_away_evidence_linked_to_the_completed_obligation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "evidence")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "evidence task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: "verified".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("proof/result.txt").unwrap(),
        content_hash: ContentHash::sha256(b"verified result"),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .attach_work_evidence(CommandId::new(), task, item, 1, owner, evidence.clone())
        .unwrap();

    let interval = AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
        )
        .unwrap();

    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    let completed = page
        .items
        .iter()
        .find(|entry| entry.kind == BriefingKind::WorkCompleted)
        .unwrap();
    assert_eq!(completed.task, Some(task));
    assert_eq!(completed.evidence, vec![evidence]);
    assert_eq!(completed.summary.as_deref(), Some("evidence task"));
    assert_eq!(completed.reason.as_deref(), Some("completed"));
    assert_eq!(completed.detail, None);
}

#[test]
fn briefing_includes_pre_interval_waiting_from_its_source_event() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("waiting.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "waiting")
        .unwrap();
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "blocked task".to_owned(),
            outcome: "complete the task".to_owned(),
            done_condition: "obligation is unblocked".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let blocked = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            owner,
            Some("waiting".into()),
        )
        .unwrap();
    let first_blocked_cursor = blocked.last_cursor.unwrap();
    let unblocked = store
        .set_obligation_blocked(CommandId::new(), task, item, 2, owner, None)
        .unwrap();
    let unblocked_cursor = unblocked.last_cursor.unwrap();
    let blocked_again = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            3,
            owner,
            Some("waiting again".into()),
        )
        .unwrap();
    let blocked_cursor = blocked_again.last_cursor.unwrap();
    assert!(first_blocked_cursor < unblocked_cursor);
    assert!(unblocked_cursor < blocked_cursor);
    let interval = AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    let start_cursor = store
        .with_connection(|connection| {
            let transaction = connection.transaction()?;
            let (_, interval) = load_presence(&transaction, Some(interval))?;
            Ok(interval.unwrap().start_cursor)
        })
        .unwrap();
    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].kind, BriefingKind::Waiting);
    assert_eq!(page.items[0].task, Some(task));
    assert_eq!(page.items[0].cursor, blocked_cursor);
    assert_eq!(page.items[0].summary.as_deref(), Some("blocked task"));
    assert_eq!(page.items[0].reason.as_deref(), Some("waiting again"));
    assert_eq!(page.items[0].detail, None);
    assert!(unblocked_cursor < page.items[0].cursor);
    assert!(page.items[0].cursor < start_cursor);

    store
        .set_obligation_blocked(CommandId::new(), task, item, 4, owner, None)
        .unwrap();
    let after_unblock = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert!(after_unblock.items.is_empty());
}
