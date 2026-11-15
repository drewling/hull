use super::*;
use hull_core::{
    AwayIntervalId, AwayPolicyRevision, CommandId, ContentHash, PresenceMode, ProjectId,
    ProjectRelativePath, Scope, SeatId, TaskId,
};

#[test]
fn large_unrelated_task_does_not_truncate_later_briefing_activity() {
    const LARGE_TITLE_BYTES: usize = 1024 * 1024 + 1;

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
    let completed_task = create_work(&store, project, owner);
    let newer_completed_task = create_work(&store, project, owner);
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

    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();

    assert_eq!(briefing.items.len(), 2);
    assert_eq!(briefing.items[0].task, Some(newer_completed_task));
    assert_eq!(briefing.items[1].task, Some(completed_task));
    assert!(
        (briefing.items[0].occurred_at, &briefing.items[0].id)
            > (briefing.items[1].occurred_at, &briefing.items[1].id)
    );
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> TaskId {
    let task = TaskId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "briefing task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: "verified".to_owned(),
            owner,
            source_revision: None,
        })
        .unwrap();
    task
}

fn complete_work(store: &Store, task: TaskId, owner: SeatId) {
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("proof/done.txt").unwrap(),
        content_hash: ContentHash::sha256(b"done"),
        media_type: None,
    };
    store
        .complete_work_with_evidence(task, owner, vec![evidence])
        .unwrap();
}

#[test]
fn completion_rejects_wrong_owner_and_repeated_completion_without_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("completion.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "Completion", directory.path())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "Owner", "worker")
        .unwrap();
    let task = create_work(&store, project, owner);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("proof/done.txt").unwrap(),
        content_hash: ContentHash::sha256(b"done"),
        media_type: None,
    };
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.complete_work_with_evidence(task, SeatId::new(), vec![evidence.clone()]),
        Err(StoreError::WrongOwner)
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    store
        .complete_work_with_evidence(task, owner, vec![evidence.clone()])
        .unwrap();
    let completed = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.complete_work_with_evidence(task, owner, vec![evidence]),
        Err(StoreError::TaskNotActive)
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), completed);
}

#[test]
fn completion_rejects_more_evidence_than_readers_support_without_mutating_task() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence-count.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "evidence count",
            "/project".as_ref(),
        )
        .unwrap();
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let task = create_work(&store, project, owner);
    let before = store.work_snapshot(project, task, 100).unwrap();
    let evidence = (0..=MAX_WORK_OUTCOME_EVIDENCE_REFS)
        .map(|index| ArtifactRef {
            path: ProjectRelativePath::new(format!("proof/{index}.txt")).unwrap(),
            content_hash: ContentHash::sha256(index.to_string().as_bytes()),
            media_type: None,
        })
        .collect();

    let result = store.complete_work_with_evidence(task, owner, evidence);

    assert!(matches!(result, Err(StoreError::LimitExceeded)));
    let after = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(after.state, crate::TaskState::Pending);
    assert!(after.evidence.is_empty());
    assert!(after.completion.is_none());
    assert_eq!(after, before);
}

#[test]
fn completion_rejects_oversized_evidence_before_mutating_task() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence-bytes.sqlite3")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "evidence bytes",
            "/project".as_ref(),
        )
        .unwrap();
    let owner = SeatId::new();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let task = create_work(&store, project, owner);
    let before = store.work_snapshot(project, task, 100).unwrap();
    let evidence = (0..MAX_WORK_OUTCOME_EVIDENCE_REFS)
        .map(|index| ArtifactRef {
            path: ProjectRelativePath::new(format!("proof/{index}.txt")).unwrap(),
            content_hash: ContentHash::sha256(index.to_string().as_bytes()),
            media_type: Some("x".repeat(40_000)),
        })
        .collect();

    let result = store.complete_work_with_evidence(task, owner, evidence);

    assert!(matches!(result, Err(StoreError::LimitExceeded)));
    let after = store.work_snapshot(project, task, 100).unwrap();
    assert_eq!(after.state, crate::TaskState::Pending);
    assert!(after.evidence.is_empty());
    assert!(after.completion.is_none());
    assert_eq!(after, before);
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
    let task = create_work(&store, project, owner);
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
        Err(StoreError::LimitExceeded)
    ));
    assert!(matches!(
        store.away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        }),
        Err(StoreError::LimitExceeded)
    ));

    let excessive_count = format!("[{}]", vec!["null"; MAX_BRIEFING_EVIDENCE + 1].join(","));
    rusqlite::Connection::open(&path)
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
            include_host: false,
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
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "evidence task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: "verified".to_owned(),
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
        .complete_work_with_evidence(task, owner, vec![evidence.clone()])
        .unwrap();

    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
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
fn returned_briefing_marks_truncated_blocker_and_keeps_its_interval_preview() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("truncated-blocker.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "waiting", "/project".as_ref())
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let task = create_work(&store, project, owner);
    let interval = AwayIntervalId::new();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::FIRST,
        PresenceMode::Away,
    );
    store
        .set_task_blocked(CommandId::new(), task, owner, Some("x".repeat(700)))
        .unwrap();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::new(2).unwrap(),
        PresenceMode::Present,
    );
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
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
    let task = create_work(&store, project, owner);
    let later_task = create_work(&store, project, owner);
    let interval_task = create_work(&store, project, owner);
    store
        .set_task_blocked(
            CommandId::new(),
            interval_task,
            owner,
            Some("waiting during interval".into()),
        )
        .unwrap();
    store
        .set_task_blocked(CommandId::new(), task, owner, Some("waiting".into()))
        .unwrap();
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    store
        .set_task_blocked(CommandId::new(), task, owner, Some("waiting again".into()))
        .unwrap();
    let interval = AwayIntervalId::new();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::FIRST,
        PresenceMode::Away,
    );
    let briefing = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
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
    let carried_id = carried.id.clone();
    let carried_at = carried.occurred_at;

    store
        .set_task_blocked(CommandId::new(), interval_task, owner, None)
        .unwrap();
    set_interval_presence(
        &store,
        interval,
        AwayPolicyRevision::new(2).unwrap(),
        PresenceMode::Present,
    );
    store
        .set_task_blocked(CommandId::new(), task, owner, None)
        .unwrap();
    store
        .set_task_blocked(
            CommandId::new(),
            later_task,
            owner,
            Some("blocked later".into()),
        )
        .unwrap();
    drop(store);
    let store = Store::open(directory.path().join("waiting.sqlite3")).unwrap();
    let reopened = store
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
            include_host: false,
        })
        .unwrap();
    assert_eq!(reopened.items.len(), 1);
    assert_eq!(reopened.items[0].task, Some(task));
    assert_eq!(reopened.items[0].id, carried_id);
    assert_eq!(reopened.items[0].occurred_at, carried_at);
    assert_eq!(reopened.items[0].reason.as_deref(), Some("waiting again"));
}

fn set_interval_presence(
    store: &Store,
    interval: AwayIntervalId,
    revision: AwayPolicyRevision,
    mode: PresenceMode,
) {
    store
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: revision,
            mode,
            interval: Some(interval),
        })
        .unwrap();
}

#[test]
fn completion_rejects_oversized_persisted_evidence_before_decoding_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("completion-evidence-bounds.sqlite3");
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
        .create_seat(CommandId::new(), project, owner, "Owner", "Worker")
        .unwrap();
    let task = create_work(&store, project, owner);
    let connection = rusqlite::Connection::open(&path).unwrap();
    for evidence_json in [
        format!("[\"{}\"]", "x".repeat(MAX_WORK_EVIDENCE_BYTES + 1)),
        format!("[{}]", vec!["null"; MAX_BRIEFING_EVIDENCE + 1].join(",")),
    ] {
        connection
            .execute(
                "UPDATE tasks SET evidence_json=?1 WHERE id=?2",
                params![evidence_json, task.to_string()],
            )
            .unwrap();
        let evidence = ArtifactRef {
            path: ProjectRelativePath::new("proof/done.txt").unwrap(),
            content_hash: ContentHash::sha256(b"done"),
            media_type: None,
        };
        assert!(matches!(
            store.complete_work_with_evidence(task, owner, vec![evidence],),
            Err(StoreError::LimitExceeded)
        ));
        let state: String = connection
            .query_row(
                "SELECT state FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, "pending");
    }
}
