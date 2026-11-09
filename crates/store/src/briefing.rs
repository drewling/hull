use hull_core::{
    Actor, ArtifactRef, BriefingIncomplete, BriefingItem, BriefingKind, BriefingPage,
    BriefingPageInput, DecisionId, EventCursor, EventEnvelope, RunId, TaskId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

mod projection;

use projection::BriefingProjection;

use crate::away::load_presence;
use crate::{Store, StoreError, current_cursor};

const MAX_BRIEFING_EVIDENCE: usize = 32;
const MAX_EVENT_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct Candidate {
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    run: Option<RunId>,
    summary: Option<String>,
    detail: Option<String>,
    reason: Option<String>,
    evidence: Vec<ArtifactRef>,
    tool_activity: Vec<hull_core::ToolActivitySummary>,
}

const MAX_BRIEFING_TEXT_CHARS: usize = 512;

pub(super) fn briefing_text(value: &str) -> String {
    let mut chars = value.chars();
    let mut bounded = chars
        .by_ref()
        .take(MAX_BRIEFING_TEXT_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        bounded.push('…');
    }
    bounded
}

impl Store {
    /// Reads an event-derived briefing for the caller-authorized projects.
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    ///
    /// # Errors
    /// Returns an error when authorization, journal integrity, or bounds fail.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "The owned query input defines the authorization and cursor boundary for one briefing page."
    )]
    pub fn briefing_page(&self, input: BriefingPageInput) -> Result<BriefingPage, StoreError> {
        if input.actor != Actor::User {
            return Err(StoreError::BriefingNotAuthorized);
        }
        if input.authorized_projects.is_empty() {
            return Err(StoreError::LimitExceeded);
        }
        let mut projects = input.authorized_projects;
        projects.sort_unstable();
        projects.dedup();

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, interval) = load_presence(&transaction, Some(input.interval))?;
            let interval = interval.ok_or(StoreError::AwayIntervalNotFound)?;
            let committed = current_cursor(&transaction)?;
            let start = interval.start_cursor;
            let high_water = interval.ended.as_ref().map_or(committed, |end| end.end_cursor);
            let mut projection = BriefingProjection::new(start);
            let mut fully_scanned_projects = Vec::new();
            let mut incomplete = None;
            'project_scan: for (project_index, project) in projects.iter().enumerate() {
                let mut blocker_project_scanned_through = None;
                let max_payload_bytes = i64::try_from(MAX_EVENT_PAYLOAD_BYTES)
                    .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                let mut carry_in = transaction.prepare(
                    "SELECT e.cursor,CASE WHEN length(CAST(e.payload AS BLOB))<=?4 THEN e.payload END,length(CAST(e.payload AS BLOB))
                     FROM events e JOIN (
                         SELECT b.event_cursor AS cursor
                         FROM away_interval_blockers b
                         WHERE b.interval_id=?1 AND b.project_id=?2 AND b.event_cursor<=?3
                         UNION
                         SELECT d.cursor
                         FROM decision_snapshots d
                         WHERE d.project_id=?2 AND d.cursor<=?3 AND d.state='open'
                           AND d.cursor=(
                               SELECT MAX(latest.cursor) FROM decision_snapshots latest
                               WHERE latest.project_id=d.project_id
                                 AND latest.decision_id=d.decision_id AND latest.cursor<=?3
                           )
                     ) state ON state.cursor=e.cursor
                     WHERE e.project_id=?2 ORDER BY e.cursor ASC",
                )?;
                let carry_rows = carry_in.query_map(
                    params![
                        input.interval.to_string(),
                        project.to_string(),
                        to_i64(start)?,
                        max_payload_bytes,
                    ],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )?;
                for row in carry_rows {
                    let (stored_cursor, payload, payload_bytes) = row?;
                    let payload_bytes = usize::try_from(payload_bytes)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                    if payload_bytes > MAX_EVENT_PAYLOAD_BYTES {
                        let blocked_cursor = EventCursor::new(
                            u64::try_from(stored_cursor)
                                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        );
                        incomplete = Some(BriefingIncomplete {
                            blocked_project: *project,
                            blocked_cursor,
                            payload_bytes,
                            payload_limit_bytes: MAX_EVENT_PAYLOAD_BYTES,
                            blocker_project_scanned_through,
                            fully_scanned_projects,
                            projects_not_fully_scanned: projects[project_index..].to_vec(),
                            tool_activity_may_be_incomplete: true,
                        });
                        break 'project_scan;
                    }
                    let envelope = decode_briefing_event(
                        stored_cursor,
                        payload.ok_or(StoreError::LimitExceeded)?,
                        *project,
                    )?;
                    blocker_project_scanned_through = Some(envelope.cursor);
                    projection.push(&transaction, envelope)?;
                }
                drop(carry_in);

                let mut statement = transaction.prepare(
                    "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?4 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC",
                )?;
                let rows = statement.query_map(
                    params![project.to_string(), to_i64(start)?, to_i64(high_water)?, max_payload_bytes],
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
                        let blocked_cursor = EventCursor::new(
                            u64::try_from(stored_cursor)
                                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        );
                        incomplete = Some(BriefingIncomplete {
                            blocked_project: *project,
                            blocked_cursor,
                            payload_bytes,
                            payload_limit_bytes: MAX_EVENT_PAYLOAD_BYTES,
                            blocker_project_scanned_through,
                            fully_scanned_projects,
                            projects_not_fully_scanned: projects[project_index..].to_vec(),
                            tool_activity_may_be_incomplete: true,
                        });
                        break 'project_scan;
                    }
                    let envelope = decode_briefing_event(
                        stored_cursor,
                        payload.ok_or(StoreError::LimitExceeded)?,
                        *project,
                    )?;
                    blocker_project_scanned_through = Some(envelope.cursor);
                    projection.push(&transaction, envelope)?;
                }
                fully_scanned_projects.push(*project);
            }
            let mut candidates = projection.finish();
            projection::attach_tool_activity(
                &transaction,
                &projects,
                start,
                high_water,
                &mut candidates,
                incomplete.as_ref(),
            )?;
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
                    summary: candidate.summary,
                    detail: candidate.detail,
                    reason: candidate.reason,
                    evidence: candidate.evidence,
                    tool_activity: candidate.tool_activity,
                })
            }).collect::<Result<Vec<_>, StoreError>>()?;
            transaction.commit()?;
            Ok(BriefingPage {
                interval: input.interval,
                high_water,
                items,
                incomplete,
            })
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
        summary: None,
        detail: None,
        reason: None,
        evidence,
        tool_activity: Vec::new(),
    }
}

fn to_i64(cursor: EventCursor) -> Result<i64, StoreError> {
    i64::try_from(cursor.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn decode_briefing_event(
    stored_cursor: i64,
    payload: String,
    project: hull_core::ProjectId,
) -> Result<EventEnvelope, StoreError> {
    let envelope: EventEnvelope = serde_json::from_str(&payload)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if u64::try_from(stored_cursor)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != envelope.cursor.get()
        || envelope.scope.project() != Some(project)
    {
        return Err(StoreError::MalformedRecord);
    }
    Ok(envelope)
}

fn parse_task(value: &str) -> Result<TaskId, StoreError> {
    serde_json::from_str(&format!("\"{value}\""))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

#[cfg(test)]
mod tests;
