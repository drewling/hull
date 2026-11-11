use super::*;
use hull_core::{
    AwayIntervalId, AwayPolicyRevision, CommandId, ContentHash, DomainEvent, EventEnvelope,
    PresenceMode, ProjectId, ProjectRelativePath, QueueItemId, Scope, SeatId, TaskId,
};

#[test]
fn large_event_does_not_truncate_later_briefing_activity() {
    const PREVIOUS_EVENT_SCAN_LIMIT_BYTES: usize = 1024 * 1024;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("briefing-large-event.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "large event test",
            "/project".as_ref(),
        )
        .unwrap();

    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "Briefing seat", "Worker")
        .unwrap();
    let (completed_task, completed_item) = create_work(&store, project, owner);
    let (newer_completed_task, newer_completed_item) = create_work(&store, project, owner);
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
    let (large_task, _) = create_work(&store, project, owner);

    let connection = rusqlite::Connection::open(&path).unwrap();
    let events = {
        let mut statement = connection
            .prepare("SELECT cursor,payload FROM events WHERE project_id=?1 ORDER BY cursor ASC")
            .unwrap();
        statement
            .query_map([project.to_string()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let (large_cursor, large_payload) = events
        .into_iter()
        .find_map(|(cursor, payload)| {
            let mut envelope: EventEnvelope = serde_json::from_str(&payload).ok()?;
            if !matches!(
                &envelope.event,
                DomainEvent::TaskCreated { task, .. } if *task == large_task
            ) {
                return None;
            }
            if let DomainEvent::TaskCreated { title, .. } = &mut envelope.event {
                *title = "x".repeat(PREVIOUS_EVENT_SCAN_LIMIT_BYTES + 1);
            }
            Some((cursor, serde_json::to_string(&envelope).unwrap()))
        })
        .unwrap();
    assert!(large_payload.len() > PREVIOUS_EVENT_SCAN_LIMIT_BYTES);
    connection
        .execute_batch("PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    connection
        .execute(
            "UPDATE events SET payload=?1 WHERE project_id=?2 AND cursor=?3",
            params![large_payload, project.to_string(), large_cursor],
        )
        .unwrap();
    drop(connection);

    complete_work(&store, newer_completed_task, newer_completed_item, owner);

    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();

    assert_eq!(briefing.items.len(), 2);
    assert_eq!(briefing.items[0].task, Some(newer_completed_task));
    assert_eq!(briefing.items[1].task, Some(completed_task));
    assert!(briefing.items[0].cursor > briefing.items[1].cursor);
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "briefing task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: "verified".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    (task, item)
}

fn complete_work(store: &Store, task: TaskId, item: QueueItemId, owner: SeatId) {
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("proof/done.txt").unwrap(),
        content_hash: ContentHash::sha256(b"done"),
        media_type: None,
    };
    store
        .complete_work_with_evidence(CommandId::new(), task, item, 1, owner, vec![evidence])
        .unwrap();
}

#[test]
fn oversized_task_evidence_is_rejected_before_store_materializes_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oversized-evidence.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "evidence bounds",
            "/project".as_ref(),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Evidence seat", "Worker")
        .unwrap();
    let (task, item) = create_work(&store, project, owner);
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
    complete_work(&store, task, item, owner);

    let oversized_evidence = format!("[\"{}\"]", "x".repeat(MAX_BRIEFING_EVIDENCE_BYTES + 1));
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE tasks SET evidence_json=?1 WHERE id=?2",
            params![oversized_evidence, task.to_string()],
        )
        .unwrap();

    assert!(matches!(
        store.work_snapshot(project, task, 50),
        Err(StoreError::LimitExceeded)
    ));
    assert!(matches!(
        store.away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        }),
        Err(StoreError::LimitExceeded)
    ));

    let excessive_count = format!("[{}]", vec!["null"; MAX_BRIEFING_EVIDENCE + 1].join(","));
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE tasks SET evidence_json=?1 WHERE id=?2",
            params![excessive_count, task.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        }),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn briefing_includes_evidence_linked_to_the_completed_obligation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "evidence", "/project".as_ref())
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
        .complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            1,
            owner,
            vec![evidence.clone()],
        )
        .unwrap();

    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    let completed = briefing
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
        .create_project(CommandId::new(), project, "waiting", "/project".as_ref())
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
        .set_task_blocked(CommandId::new(), task, 1, owner, Some("waiting".into()))
        .unwrap();
    let first_blocked_cursor = blocked.last_cursor.unwrap();
    let unblocked = store
        .set_task_blocked(CommandId::new(), task, 2, owner, None)
        .unwrap();
    let unblocked_cursor = unblocked.last_cursor.unwrap();
    let blocked_again = store
        .set_task_blocked(
            CommandId::new(),
            task,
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
    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert_eq!(briefing.items.len(), 1);
    assert_eq!(briefing.items[0].kind, BriefingKind::Waiting);
    assert_eq!(briefing.items[0].task, Some(task));
    assert_eq!(briefing.items[0].cursor, blocked_cursor);
    assert_eq!(briefing.items[0].summary.as_deref(), Some("blocked task"));
    assert_eq!(briefing.items[0].reason.as_deref(), Some("waiting again"));
    assert_eq!(briefing.items[0].detail, None);
    assert!(unblocked_cursor < briefing.items[0].cursor);
    assert!(briefing.items[0].cursor < start_cursor);

    store
        .set_task_blocked(CommandId::new(), task, 4, owner, None)
        .unwrap();
    let after_unblock = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert_eq!(after_unblock.items, Vec::<BriefingItem>::new());
}
