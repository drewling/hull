use super::*;
use hull_core::{
    AggregateId, AnswerOrigin, AttemptId, AwayIntervalId, AwayPolicyRevision, CommandId,
    ContentHash, DecisionAnswer, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionResponsePayload, DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency,
    DecisionValue, OwnerFence, PresenceMode, ProjectId, ProjectRelativePath, QueueItemCloseReason,
    QueueItemId, RunId, RunState, Scope, SeatId, TaskId, Timestamp, ToolActivityCategory,
    ToolActivityOutcome, ToolActivitySummary, ToolCallId, ToolCallNoDispatchOutcome,
};

fn acquire_test_owner(store: &Store, project: ProjectId, seat: SeatId, holder: &str) -> OwnerFence {
    let snapshot = store.seat_view_snapshot(project, 500).unwrap();
    if !snapshot.seats.iter().any(|record| record.seat == seat) {
        store
            .create_seat(CommandId::new(), project, seat, "Briefing seat", "Worker")
            .unwrap();
    }
    let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    let lease = store.acquire_owner(project, seat, holder, expiry).unwrap();
    lease.fence
}

#[test]
fn oversized_event_returns_folded_prefix_and_explicit_incomplete_scope() {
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
    let fence = acquire_test_owner(&store, blocked_project, owner, "briefing-overflow-test");
    let (completed_task, completed_item) = create_work(&store, blocked_project, owner);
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
    complete_work(&store, completed_task, completed_item, owner, fence);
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

fn start_activity_run(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    fence: OwnerFence,
) -> (hull_core::RunId, hull_core::AttemptId) {
    let run = hull_core::RunId::new();
    let attempt = hull_core::AttemptId::new();
    let source_revision = hull_core::SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"pinned instructions"),
    );
    let context = hull_core::RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        fence.seat,
        vec![source_revision.clone()],
    );
    store.begin_run(context).unwrap();
    store
        .start_attempt(
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "test-provider".to_owned(),
                route: "test-route".to_owned(),
                model: "test-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    (run, attempt)
}

fn record_activity_for_failed_run(
    store: &Store,
    run: hull_core::RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
) {
    store
        .record_tool_call_not_dispatched(crate::RecordToolCallNotDispatchedInput {
            command_id: CommandId::new(),
            run,
            attempt,
            call: hull_core::ToolCallId::new(),
            category: ToolActivityCategory::Team,
            outcome: hull_core::ToolCallNoDispatchOutcome::Denied,
            owner: fence.seat,
        })
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "project.read_file",
            ContentHash::sha256(b"private arguments"),
            fence.seat,
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, fence.seat)
        .unwrap();
    store
        .settle_effect(
            CommandId::new(),
            effect,
            hull_core::ToolOutcome::Success {
                content: Vec::new(),
            },
            fence.seat,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptState::Failed,
            fence.seat,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Failed, fence.seat)
        .unwrap();
}

#[test]
fn away_briefing_projects_bounded_tool_activity_for_the_terminal_run() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("briefing-tool-activity.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "tool activity")
        .unwrap();
    let fence = acquire_test_owner(&store, project, owner, "briefing-tool-activity-test");
    let (task, _) = create_work(&store, project, owner);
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

    let (run, attempt) = start_activity_run(&store, project, task, fence);
    record_activity_for_failed_run(&store, run, attempt, fence);
    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    let item = page
        .items
        .iter()
        .find(|item| item.kind == BriefingKind::Failure)
        .unwrap();
    assert_eq!(item.run, Some(run));
    assert_eq!(
        item.tool_activity,
        vec![
            ToolActivitySummary {
                category: ToolActivityCategory::ProjectFile,
                outcome: ToolActivityOutcome::Admitted,
                count: 1,
            },
            ToolActivitySummary {
                category: ToolActivityCategory::ProjectFile,
                outcome: ToolActivityOutcome::Dispatched,
                count: 1,
            },
            ToolActivitySummary {
                category: ToolActivityCategory::ProjectFile,
                outcome: ToolActivityOutcome::Succeeded,
                count: 1,
            },
            ToolActivitySummary {
                category: ToolActivityCategory::Team,
                outcome: ToolActivityOutcome::Denied,
                count: 1,
            },
        ]
    );
}

#[test]
fn away_briefing_first_page_handles_more_than_4096_activity_runs() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("briefing-many-activity-runs.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "many activity runs")
        .unwrap();
    let fence = acquire_test_owner(&store, project, owner, "briefing-many-activity-runs");
    let (task, _) = create_work(&store, project, owner);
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

    let (run, attempt) = start_activity_run(&store, project, task, fence);
    record_activity_for_failed_run(&store, run, attempt, fence);
    let scope = Scope::new(project, None, None).unwrap();
    store
        .with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for _ in 0..4096 {
                let synthetic_run = RunId::new();
                crate::append_event(
                    &transaction,
                    &scope,
                    AggregateId::Run(synthetic_run),
                    1,
                    CommandId::new(),
                    Actor::User,
                    hull_core::DomainEvent::ToolCallNotDispatched {
                        run: synthetic_run,
                        attempt: AttemptId::new(),
                        call: ToolCallId::new(),
                        category: ToolActivityCategory::Team,
                        outcome: ToolCallNoDispatchOutcome::Denied,
                    },
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
        .unwrap();

    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    let item = page
        .items
        .iter()
        .find(|item| item.kind == BriefingKind::Failure)
        .unwrap();
    assert_eq!(item.run, Some(run));
    assert!(item.tool_activity.contains(&ToolActivitySummary {
        category: ToolActivityCategory::Team,
        outcome: ToolActivityOutcome::Denied,
        count: 1,
    }));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration test verifies answer-event pins against the latest persisted decision metadata."
)]
fn decision_briefing_intersects_answer_event_pins_with_latest_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("decision-briefing.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    store
        .create_project(CommandId::new(), project, "decision")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, requester, "requester", "worker")
        .unwrap();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "decision task".to_owned(),
            outcome: "choose".to_owned(),
            done_condition: "answered".to_owned(),
            first_obligation: obligation,
            owner: requester,
            source_revision: None,
        })
        .unwrap();
    let fence = acquire_test_owner(&store, project, requester, "decision-briefing-test");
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

    let pinned = ArtifactRef {
        path: ProjectRelativePath::new("decision/pinned.txt").unwrap(),
        content_hash: ContentHash::sha256(b"pinned"),
        media_type: Some("text/plain".to_owned()),
    };
    let later = ArtifactRef {
        path: ProjectRelativePath::new("decision/later.txt").unwrap(),
        content_hash: ContentHash::sha256(b"later"),
        media_type: Some("text/plain".to_owned()),
    };
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(obligation),
            requester,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option?".to_owned(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Use pinned evidence".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: vec![pinned.clone()],
        proposal: None,
        review_links: Vec::new(),
    };
    store
        .create_decision(crate::CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(crate::AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            fence: Some(fence),
            user_override_reason: None,
        })
        .unwrap();
    let answer = DecisionAnswer {
        decision,
        expected_revision: DecisionRevision::new(2).unwrap(),
        command: CommandId::new(),
        actor: Actor::User,
        origin: AnswerOrigin::Manual,
        selected_option: option,
        payload: DecisionResponsePayload::Choose {
            value: DecisionValue::Text("pinned".to_owned()),
        },
        proposal: None,
        note: Some("The pinned evidence remains authoritative.".to_owned()),
    };
    store
        .answer_decision(crate::AnswerDecisionInput {
            answer,
            fence: None,
            continuation_wake: None,
        })
        .unwrap();
    drop(store);

    // Simulate metadata containing a later-added reference absent from the answered event.
    let connection = rusqlite::Connection::open(&database).unwrap();
    let mut snapshot: serde_json::Value = connection
        .query_row(
            "SELECT snapshot_json FROM decision_snapshots WHERE decision_id=?1 ORDER BY cursor DESC LIMIT 1",
            [decision.to_string()],
            |row| row.get::<_, String>(0),
        )
        .map(|json| serde_json::from_str(&json).unwrap())
        .unwrap();
    snapshot["request"]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::to_value(&later).unwrap());
    connection
        .execute(
            "UPDATE decision_snapshots SET snapshot_json=?1 WHERE decision_id=?2 AND cursor=(SELECT MAX(cursor) FROM decision_snapshots WHERE decision_id=?2)",
            params![serde_json::to_string(&snapshot).unwrap(), decision.to_string()],
        )
        .unwrap();
    drop(connection);

    let store = Store::open(&database).unwrap();
    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    let answered = page
        .items
        .iter()
        .find(|item| item.kind == BriefingKind::DecisionAnswered)
        .unwrap();
    assert_eq!(answered.evidence, vec![pinned]);
    assert_eq!(
        answered.reason.as_deref(),
        Some("The pinned evidence remains authoritative.")
    );
    assert_eq!(
        answered.detail.as_deref(),
        Some("Use pinned evidence · pinned")
    );
    assert!(!answered.evidence.contains(&later));
}

#[test]
fn public_store_rejects_multibyte_event_payload_over_byte_ceiling() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("briefing-payload-limit.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "payload limit")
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
    drop(store);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let oversized = "é".repeat(600_000);
    connection
        .execute(
            "UPDATE events SET payload=json_set(payload,'$.oversize',?1) WHERE project_id=?2",
            params![oversized, project.to_string()],
        )
        .unwrap();
    drop(connection);

    let store = Store::open(&database).unwrap();
    let page = store
        .briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert_eq!(page.items, [] as [hull_core::BriefingItem; 0]);
    let incomplete = page
        .incomplete
        .expect("oversized event is reported as a blocker");
    assert_eq!(incomplete.blocked_project, project);
    assert!(incomplete.payload_bytes > incomplete.payload_limit_bytes);
    assert_eq!(
        incomplete.fully_scanned_projects,
        [] as [hull_core::ProjectId; 0]
    );
    assert_eq!(incomplete.projects_not_fully_scanned, vec![project]);
    assert!(incomplete.tool_activity_may_be_incomplete);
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
    let fence = acquire_test_owner(&store, project, owner, "briefing-evidence-test");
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
        .attach_work_evidence(CommandId::new(), task, item, 1, fence, evidence.clone())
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
    let close_receipt = store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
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
    assert_eq!(close_receipt.last_cursor, Some(completed.cursor));
    assert_eq!(completed.evidence, vec![evidence]);
    assert_eq!(completed.summary.as_deref(), Some("evidence task"));
    assert_eq!(completed.reason.as_deref(), Some("completed"));
    assert_eq!(completed.detail, None);
}

#[test]
fn public_store_evidence_limit_returns_32_and_rejects_33() {
    let (_directory, store, project, interval, _task, mut expected) = evidence_briefing_fixture(32);
    expected.sort_by_key(|artifact| artifact.path.to_string());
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
        .find(|item| item.kind == BriefingKind::WorkCompleted)
        .unwrap();
    assert_eq!(completed.evidence, expected);

    let (_directory, store, project, interval, _task, _) = evidence_briefing_fixture(33);
    assert!(matches!(
        store.briefing_page(BriefingPageInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        }),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
fn evidence_cursor_survives_current_schema_reopen_without_changing_events_or_receipts() {
    let (directory, store, _project, _interval, task, _) = evidence_briefing_fixture(1);
    let database = directory.path().join("evidence-limit.sqlite3");
    drop(store);
    let before = rusqlite::Connection::open(&database).unwrap();
    let events_before: Vec<(i64, String, String)> = {
        let mut statement = before
            .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let sequence_before: i64 = before
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let receipts_before: Vec<(String, String, String)> = {
        let mut statement = before
            .prepare(
                "SELECT command_id,payload_hash,receipt_json FROM receipts ORDER BY command_id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    drop(before);

    let reopened = Store::open(&database).unwrap();
    drop(reopened);
    let after = rusqlite::Connection::open(&database).unwrap();
    let events_after: Vec<(i64, String, String)> = {
        let mut statement = after
            .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let sequence_after: i64 = after
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let receipts_after: Vec<(String, String, String)> = {
        let mut statement = after
            .prepare(
                "SELECT command_id,payload_hash,receipt_json FROM receipts ORDER BY command_id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let evidence_cursor: i64 = after
        .query_row(
            "SELECT event_cursor FROM work_evidence WHERE task_id=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let expected_cursor: i64 = after
        .query_row(
            "SELECT MIN(cursor) FROM events WHERE project_id=(SELECT project_id FROM tasks WHERE id=?1) AND json_extract(payload,'$.event.kind')='work_evidence_attached' AND json_extract(payload,'$.event.data.task')=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(events_after, events_before);
    assert_eq!(sequence_after, sequence_before);
    assert_eq!(receipts_after, receipts_before);
    assert_eq!(evidence_cursor, expected_cursor);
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
    let fence = acquire_test_owner(&store, project, owner, "briefing-waiting-test");
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: hull_core::Scope::new(project, None, None).unwrap(),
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
            fence,
            Some("waiting".into()),
        )
        .unwrap();
    let first_blocked_cursor = blocked.last_cursor.unwrap();
    let unblocked = store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    let unblocked_cursor = unblocked.last_cursor.unwrap();
    let blocked_again = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            3,
            fence,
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
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = hull_core::QueueItemId::new();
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

fn complete_work(store: &Store, task: TaskId, item: QueueItemId, owner: SeatId, fence: OwnerFence) {
    store
        .close_queue_item(
            CommandId::new(),
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .unwrap();
}

fn evidence_briefing_fixture(
    evidence_count: usize,
) -> (
    tempfile::TempDir,
    Store,
    ProjectId,
    AwayIntervalId,
    TaskId,
    Vec<ArtifactRef>,
) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence-limit.sqlite3")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    store
        .create_project(CommandId::new(), project, "evidence limit")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, owner, "owner", "worker")
        .unwrap();
    let fence = acquire_test_owner(&store, project, owner, "briefing-evidence-limit-test");
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(crate::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "evidence limit task".to_owned(),
            outcome: "completed".to_owned(),
            done_condition: "verified".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    let mut evidence = Vec::new();
    for revision in 1..=evidence_count {
        let reference = ArtifactRef {
            path: ProjectRelativePath::new(format!("proof/{revision}.txt")).unwrap(),
            content_hash: ContentHash::sha256(revision.to_string().as_bytes()),
            media_type: Some("text/plain".to_owned()),
        };
        store
            .attach_work_evidence(
                CommandId::new(),
                task,
                item,
                u64::try_from(revision).unwrap(),
                fence,
                reference.clone(),
            )
            .unwrap();
        evidence.push(reference);
    }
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
    complete_work(&store, task, item, owner, fence);
    (directory, store, project, interval, task, evidence)
}
