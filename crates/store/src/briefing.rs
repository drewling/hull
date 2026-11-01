use hull_core::{
    Actor, ArtifactRef, BriefingCursor, BriefingItem, BriefingKind, BriefingPage,
    BriefingPageInput, DecisionId, EventCursor, EventEnvelope, RunId, TaskId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

mod projection;

use projection::BriefingProjection;

use crate::away::load_presence;
use crate::{Store, StoreError, current_cursor};

const BRIEFING_CURSOR_SCHEMA: u32 = 1;
const MAX_AUTHORIZED_PROJECTS: usize = 128;
const MAX_BRIEFING_PAGE_LIMIT: usize = 100;
const MAX_BRIEFING_EVIDENCE: usize = 32;
const MAX_BRIEFING_CURSOR_BYTES: usize = 16 * 1024;
const MAX_EVENT_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct BriefingCursorClaims {
    schema: u32,
    interval: hull_core::AwayIntervalId,
    actor: Actor,
    projects: Vec<hull_core::ProjectId>,
    start_cursor: EventCursor,
    high_water: EventCursor,
    last_cursor: EventCursor,
}

#[derive(Clone)]
struct Candidate {
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    run: Option<RunId>,
    evidence: Vec<ArtifactRef>,
    tool_activity: Vec<hull_core::ToolActivitySummary>,
}

impl Store {
    /// Reads a stable, bounded event-derived briefing page for the caller-authorized projects.
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    ///
    /// # Errors
    /// Returns an error when authorization, cursor validation, journal integrity, or bounds fail.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "The owned query input defines the authorization and cursor boundary for one bounded briefing page."
    )]
    pub fn briefing_page(&self, input: BriefingPageInput) -> Result<BriefingPage, StoreError> {
        if input.actor != Actor::User {
            return Err(StoreError::BriefingNotAuthorized);
        }
        if input.limit == 0
            || input.limit > MAX_BRIEFING_PAGE_LIMIT
            || input.authorized_projects.is_empty()
            || input.authorized_projects.len() > MAX_AUTHORIZED_PROJECTS
        {
            return Err(StoreError::LimitExceeded);
        }
        let mut projects = input.authorized_projects.clone();
        projects.sort_unstable();
        projects.dedup();

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, interval) = load_presence(&transaction, Some(input.interval))?;
            let interval = interval.ok_or(StoreError::AwayIntervalNotFound)?;
            let committed = current_cursor(&transaction)?;
            let start = interval.start_cursor;
            let high_water = interval.ended.as_ref().map_or(committed, |end| end.end_cursor);
            let (after, high_water) = match input.cursor.as_ref() {
                Some(cursor) => {
                    let claims = decode_page_cursor(cursor)?;
                    if claims.schema != BRIEFING_CURSOR_SCHEMA || claims.interval != input.interval
                        || claims.actor != input.actor || claims.projects != projects
                        || claims.start_cursor != start
                        || claims.last_cursor > claims.high_water
                        || claims.high_water > committed || claims.high_water < start
                        || interval
                            .ended
                            .as_ref()
                            .is_some_and(|end| claims.high_water > end.end_cursor)
                    {
                        return Err(StoreError::InvalidBriefingCursor);
                    }
                    (claims.last_cursor, claims.high_water)
                }
                None => (EventCursor::ZERO, high_water),
            };

            let mut projection = BriefingProjection::new(
                start,
                high_water,
                after,
                input.limit.saturating_add(1),
            );
            for project in &projects {
                let mut statement = transaction.prepare(
                    "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?4 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        to_i64(EventCursor::ZERO)?,
                        to_i64(high_water)?,
                        i64::try_from(MAX_EVENT_PAYLOAD_BYTES)
                            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    ],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )?;
                for row in rows {
                    let (stored_cursor, payload, payload_bytes) = row?;
                    let payload_bytes = usize::try_from(payload_bytes)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                    if payload_bytes > MAX_EVENT_PAYLOAD_BYTES {
                        return Err(StoreError::LimitExceeded);
                    }
                    let payload = payload.ok_or(StoreError::LimitExceeded)?;
                    let envelope: EventEnvelope = serde_json::from_str(&payload)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                    if u64::try_from(stored_cursor).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                        != envelope.cursor.get()
                        || envelope.scope.project() != Some(*project)
                    {
                        return Err(StoreError::MalformedRecord);
                    }
                    projection.push(&transaction, envelope)?;
                }
            }
            let mut candidates: Vec<_> = projection.finish().into_iter()
                .filter(|candidate| {
                    (candidate.kind == BriefingKind::Waiting
                        || candidate.envelope.cursor > start)
                        && candidate.envelope.cursor > after
                        && candidate.envelope.cursor <= high_water
                })
                .collect();
            candidates.sort_by_key(|candidate| candidate.envelope.cursor);
            let has_more = candidates.len() > input.limit;
            candidates.truncate(input.limit);
            projection::attach_tool_activity(
                &transaction,
                &projects,
                start,
                high_water,
                &mut candidates,
            )?;
            for candidate in &candidates {
                if candidate.evidence.len() > MAX_BRIEFING_EVIDENCE {
                    return Err(StoreError::LimitExceeded);
                }
            }
            let next = if has_more {
                let last_cursor = candidates.last().ok_or(StoreError::MalformedRecord)?.envelope.cursor;
                Some(encode_page_cursor(&BriefingCursorClaims {
                    schema: BRIEFING_CURSOR_SCHEMA,
                    interval: input.interval,
                    actor: input.actor,
                    projects,
                    start_cursor: start,
                    high_water,
                    last_cursor,
                })?)
            } else { None };
            let items = candidates.into_iter().map(|candidate| {
                let project = candidate.envelope.scope.project().ok_or(StoreError::MalformedRecord)?;
                Ok(BriefingItem {
                    event: candidate.envelope.id,
                    cursor: candidate.envelope.cursor,
                    project,
                    kind: candidate.kind,
                    task: candidate.task,
                    decision: candidate.decision,
                    run: candidate.run,
                    evidence: candidate.evidence,
                    tool_activity: candidate.tool_activity,
                })
            }).collect::<Result<Vec<_>, StoreError>>()?;
            transaction.commit()?;
            Ok(BriefingPage { interval: input.interval, high_water, items, next })
        })
    }
}

fn load_work_evidence(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
    item: hull_core::QueueItemId,
    completion_cursor: EventCursor,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT CASE WHEN length(CAST(e.artifact_json AS BLOB))<=?6 THEN e.artifact_json END FROM work_evidence e JOIN tasks t ON t.id=e.task_id JOIN queue_items q ON q.id=e.item_id AND q.task_id=e.task_id WHERE e.task_id=?1 AND e.item_id=?2 AND t.project_id=?3 AND e.event_cursor IS NOT NULL AND e.event_cursor<=?4 ORDER BY e.artifact_json LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![
            task.to_string(),
            item.to_string(),
            project.to_string(),
            to_i64(completion_cursor)?,
            i64::try_from(MAX_BRIEFING_EVIDENCE + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            i64::try_from(MAX_EVENT_PAYLOAD_BYTES)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
        ],
        |row| row.get::<_, Option<String>>(0),
    )?;
    let mut evidence = Vec::new();
    for row in rows {
        if evidence.len() == MAX_BRIEFING_EVIDENCE {
            return Err(StoreError::LimitExceeded);
        }
        let encoded = row?.ok_or(StoreError::LimitExceeded)?;
        if encoded.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(StoreError::LimitExceeded);
        }
        evidence.push(
            serde_json::from_str(&encoded)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        );
    }
    Ok(evidence)
}

fn decision_evidence(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    decision: DecisionId,
    cursor: EventCursor,
    pinned: &[ArtifactRef],
) -> Result<Vec<ArtifactRef>, StoreError> {
    if pinned.len() > MAX_BRIEFING_EVIDENCE {
        return Err(StoreError::LimitExceeded);
    }
    let current: Option<Option<String>> = transaction
        .query_row(
            "SELECT CASE WHEN length(CAST(snapshot_json AS BLOB))<=?4 THEN snapshot_json END FROM decision_snapshots WHERE project_id=?1 AND decision_id=?2 AND cursor<=?3 ORDER BY cursor DESC LIMIT 1",
            params![
                project.to_string(),
                decision.to_string(),
                i64::try_from(cursor.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                i64::try_from(MAX_EVENT_PAYLOAD_BYTES).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            ],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(Vec::new());
    };
    let current = current.ok_or(StoreError::LimitExceeded)?;
    let snapshot: hull_core::DecisionSnapshot = serde_json::from_str(&current)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if snapshot.request.scope.project() != project || snapshot.request.id != decision {
        return Err(StoreError::MalformedRecord);
    }
    Ok(pinned
        .iter()
        .filter(|artifact| snapshot.request.evidence.contains(artifact))
        .cloned()
        .collect())
}

fn candidate(
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    run: Option<RunId>,
    evidence: Vec<ArtifactRef>,
) -> Candidate {
    Candidate {
        envelope,
        kind,
        task,
        decision,
        run,
        evidence,
        tool_activity: Vec::new(),
    }
}

fn encode_page_cursor(claims: &BriefingCursorClaims) -> Result<BriefingCursor, StoreError> {
    let encoded = serde_json::to_string(claims)?;
    if encoded.len() > MAX_BRIEFING_CURSOR_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    Ok(BriefingCursor::from_encoded(encoded))
}

fn decode_page_cursor(cursor: &BriefingCursor) -> Result<BriefingCursorClaims, StoreError> {
    if cursor.as_encoded().len() > MAX_BRIEFING_CURSOR_BYTES {
        return Err(StoreError::InvalidBriefingCursor);
    }
    serde_json::from_str(cursor.as_encoded())
        .map_err(|source| StoreError::caused(StoreError::InvalidBriefingCursor, source))
}

fn to_i64(cursor: EventCursor) -> Result<i64, StoreError> {
    i64::try_from(cursor.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn parse_task(value: &str) -> Result<TaskId, StoreError> {
    serde_json::from_str(&format!("\"{value}\""))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CURRENT_SCHEMA_VERSION;
    use hull_core::{
        AwayIntervalId, AwayPolicyRevision, CommandId, ContentHash,
        OwnerFence, PresenceMode, ProjectId, ProjectRelativePath, QueueItemCloseReason,
        QueueItemId, Scope, SeatId, TaskId, Timestamp,
    };

    fn acquire_test_owner(
        store: &Store,
        project: ProjectId,
        seat: SeatId,
        holder: &str,
    ) -> OwnerFence {
        let snapshot = store.seat_view_snapshot(project, 500).unwrap();
        if !snapshot.seats.iter().any(|record| record.seat == seat) {
            store
                .create_seat(CommandId::new(), project, seat, "Briefing seat", "Worker")
                .unwrap();
        }
        let operation = store.begin_project_operation(project).unwrap();
        let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
        let lease = store
            .acquire_owner(seat, holder, expiry, &operation.as_ref())
            .unwrap();
        operation.complete_without_generation(store).unwrap();
        lease.fence
    }

    #[test]
    fn public_store_cursor_survives_return_and_reopen_without_widening() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("briefing.sqlite3");
        let store = Store::open(&path).unwrap();
        let first_project = ProjectId::new();
        let second_project = ProjectId::new();
        store
            .create_project(CommandId::new(), first_project, "first")
            .unwrap();
        store
            .create_project(CommandId::new(), second_project, "second")
            .unwrap();

        let owner = SeatId::new();
        let fence = acquire_test_owner(&store, first_project, owner, "briefing-test");
        let first = create_work(&store, first_project, owner);
        let second = create_work(&store, first_project, owner);
        let irrelevant = create_work(&store, second_project, owner);

        let interval = AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: hull_core::AwayPolicyRevision::FIRST,
                mode: hull_core::PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();

        complete_work(&store, first.0, first.1, owner, fence);
        complete_work(&store, second.0, second.1, owner, fence);
        complete_work(&store, irrelevant.0, irrelevant.1, owner, fence);

        let first = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![first_project],
                cursor: None,
                limit: 1,
            })
            .unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].project, first_project);
        let continuation = first
            .next
            .clone()
            .expect("second authorized completion remains");
        let pinned = first.high_water;

        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Present,
                interval: Some(interval),
            })
            .unwrap();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(3).unwrap(),
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })
            .unwrap();
        let later = create_work(&store, first_project, owner);
        complete_work(&store, later.0, later.1, owner, fence);
        drop(store);
        let store = Store::open(&path).unwrap();
        let second = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![first_project],
                cursor: Some(continuation),
                limit: 1,
            })
            .unwrap();
        assert_eq!(second.high_water, pinned);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].project, first_project);
        assert!(second.next.is_none());
    }















    #[test]
    fn migration_backfills_evidence_cursor_without_changing_event_rows_or_receipts() {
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
        before
            .execute_batch(
                "DROP TRIGGER IF EXISTS blocked_run_resumes_reject_generic_attempts;
             DROP TABLE IF EXISTS blocked_run_resumes;
             ALTER TABLE attempts DROP COLUMN provider_dispatch_certainty;",
            )
            .unwrap();
        before
            .execute_batch(
                "DROP TABLE routine_send_command_reservations; DROP TABLE routine_send_operations; DROP TABLE work_outcomes; ALTER TABLE work_acceptances DROP COLUMN outcome_revision; DROP INDEX manual_compact_caller_requests_by_seat; DROP TABLE manual_compact_caller_requests; DROP TABLE host_conversation_draft; DROP TABLE host_conversation_turns; DROP TABLE seat_turn_limits; DROP TABLE routine_occurrences; DROP TABLE routine_revisions; DROP TABLE routines; DROP TABLE work_execution_inputs; DROP TABLE user_model_revisions; DROP TABLE user_model_episodes; DROP TABLE user_behavior_cursors; DROP TABLE user_model_sources; DROP TABLE user_model_aggregates; DROP TABLE seat_todo_plans; DROP TABLE context_compaction_checkpoints; DROP INDEX seats_by_project_pod; ALTER TABLE seats DROP COLUMN pod_id; DROP INDEX pods_by_project_created; DROP TABLE pods; DROP INDEX projects_by_archive_order; ALTER TABLE projects DROP COLUMN archived_at; ALTER TABLE projects DROP COLUMN sort_order; ALTER TABLE projects DROP COLUMN root; ALTER TABLE runs DROP COLUMN source_queue_item_id; ALTER TABLE runs DROP COLUMN current_attempt_id; ALTER TABLE work_evidence DROP COLUMN event_cursor; ALTER TABLE queue_items DROP COLUMN handoff_context_json; PRAGMA user_version=16;",
            )
            .unwrap();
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
    fn schema_19_opens_and_future_schema_is_rejected_without_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("schema-version.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "schema version fixture")
            .unwrap();
        drop(store);
        drop(Store::open(&database).unwrap());

        let connection = rusqlite::Connection::open(&database).unwrap();
        let before_version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let before_counts: (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM receipts)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap();
        drop(connection);

        assert!(matches!(
            Store::open(&database),
            Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery))
        ));

        let connection = rusqlite::Connection::open(&database).unwrap();
        let after_version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let after_counts: (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM receipts)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(before_version, CURRENT_SCHEMA_VERSION);
        assert!(before_counts.0 > 0);
        assert!(before_counts.1 > 0);
        assert_eq!(after_version, CURRENT_SCHEMA_VERSION + 1);
        assert_eq!(after_counts, before_counts);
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

    fn complete_work(
        store: &Store,
        task: TaskId,
        item: QueueItemId,
        owner: SeatId,
        fence: OwnerFence,
    ) {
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

    fn append_duplicate_project_events(
        database: &std::path::Path,
        project: ProjectId,
        count: usize,
    ) {
        let mut connection = rusqlite::Connection::open(database).unwrap();
        let (payload, stored_project): (String, String) = connection
            .query_row(
                "SELECT payload,project_id FROM events WHERE project_id=?1 ORDER BY cursor LIMIT 1",
                [project.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let highest_cursor: i64 = connection
            .query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
                row.get(0)
            })
            .unwrap();
        let transaction = connection.transaction().unwrap();
        {
            let mut statement = transaction
                .prepare("INSERT INTO events(cursor,event_id,project_id,payload) VALUES(?1,lower(hex(randomblob(16))),?2,json_set(?3,'$.cursor',?1))")
                .unwrap();
            for offset in 1..=count {
                let offset = i64::try_from(offset).unwrap();
                statement
                    .execute(params![highest_cursor + offset, stored_project, payload])
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }

    fn append_padded_project_events(
        database: &std::path::Path,
        project: ProjectId,
        count: usize,
        padding_bytes: usize,
    ) {
        let mut connection = rusqlite::Connection::open(database).unwrap();
        let (payload, stored_project): (String, String) = connection
            .query_row(
                "SELECT payload,project_id FROM events WHERE project_id=?1 ORDER BY cursor LIMIT 1",
                [project.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let highest_cursor: i64 = connection
            .query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
                row.get(0)
            })
            .unwrap();
        let padding = "x".repeat(padding_bytes);
        let transaction = connection.transaction().unwrap();
        {
            let mut statement = transaction
                .prepare("INSERT INTO events(cursor,event_id,project_id,payload) VALUES(?1,lower(hex(randomblob(16))),?2,json_set(json_set(?3,'$.cursor',?1),'$.scan_padding',?4))")
                .unwrap();
            for offset in 1..=count {
                let offset = i64::try_from(offset).unwrap();
                statement
                    .execute(params![
                        highest_cursor + offset,
                        stored_project,
                        payload,
                        padding
                    ])
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }
}
