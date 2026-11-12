use hull_core::{
    Actor, ArtifactRef, AwayBriefing, AwayBriefingInput, AwayIntervalId, BriefingItem,
    BriefingKind, DecisionId, DecisionState, DomainEvent, EventCursor, EventEnvelope, ProjectId,
    RunId, TaskId,
};
use rusqlite::{TransactionBehavior, params};

mod projection;

use projection::BriefingProjection;

use crate::away::load_presence;
use crate::{
    MAX_WORK_OUTCOME_EVIDENCE_REFS, Store, StoreError, WorkEvidenceRecord, current_cursor,
    parse_id, work_snapshot::MAX_WORK_EVIDENCE_BYTES,
};

const MAX_BRIEFING_EVIDENCE: usize = MAX_WORK_OUTCOME_EVIDENCE_REFS;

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
}

#[derive(serde::Deserialize)]
struct BlockerSnapshot {
    project_id: ProjectId,
    task_id: TaskId,
    title: String,
    blocked_reason: String,
    evidence: serde_json::Value,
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
    #[expect(
        clippy::too_many_lines,
        reason = "The briefing authorizes one cursor window and folds its events into one bounded projection."
    )]
    pub fn away_briefing(&self, input: AwayBriefingInput) -> Result<AwayBriefing, StoreError> {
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
            let mut carry_in_items = Vec::new();
            for project in &projects {
                carry_in_items.extend(load_blocked_task_carry_in(
                    &transaction,
                    *project,
                    input.interval,
                    start,
                    interval.started_at,
                )?);
                let mut carry_decisions = transaction.prepare(
                    "SELECT e.cursor,e.payload FROM events e JOIN (
                         SELECT decision_id,MAX(cursor) AS cursor FROM events
                         WHERE project_id=?1 AND cursor<=?2 AND decision_id IS NOT NULL
                         GROUP BY decision_id
                     ) latest ON latest.cursor=e.cursor
                     ORDER BY e.cursor ASC",
                )?;
                let decision_rows = carry_decisions.query_map(
                    params![project.to_string(), to_i64(start)?],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )?;
                for row in decision_rows {
                    let (stored_cursor, payload) = row?;
                    let envelope = decode_briefing_event(stored_cursor, &payload, *project)?;
                    let is_open = matches!(
                        &envelope.event,
                        DomainEvent::DecisionCreated { snapshot }
                            | DomainEvent::DecisionRouteAdvanced { snapshot, .. }
                            if snapshot.request.state == DecisionState::Open
                    );
                    if is_open {
                        projection.push(&transaction, envelope)?;
                    }
                }
                drop(carry_decisions);

                let mut statement = transaction.prepare(
                    "SELECT cursor,payload FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC",
                )?;
                let rows = statement.query_map(
                    params![project.to_string(), to_i64(start)?, to_i64(high_water)?],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )?;
                for row in rows {
                    let (stored_cursor, payload) = row?;
                    let envelope = decode_briefing_event(
                        stored_cursor,
                        &payload,
                        *project,
                    )?;
                    projection.push(&transaction, envelope)?;
                }
            }
            let (candidates, changed_tasks) = projection.finish();
            let mut items = candidates.into_iter().map(|candidate| {
                let project = candidate.envelope.scope.project().ok_or(StoreError::MalformedRecord)?;
                Ok(BriefingItem {
                    id: candidate.envelope.id.to_string(),
                    occurred_at: candidate.envelope.occurred_at,
                    event: Some(candidate.envelope.id),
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
                })
            }).collect::<Result<Vec<_>, StoreError>>()?;
            carry_in_items.retain(|item| item.task.is_none_or(|task| !changed_tasks.contains(&task)));
            items.extend(carry_in_items);
            items.sort_by(|left, right| (right.occurred_at, &right.id).cmp(&(left.occurred_at, &left.id)));
            transaction.commit()?;
            Ok(AwayBriefing {
                interval: input.interval,
                high_water,
                items,
            })
        })
    }
}

fn load_blocked_task_carry_in(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    interval: AwayIntervalId,
    start: EventCursor,
    started_at: hull_core::Timestamp,
) -> Result<Vec<BriefingItem>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT value FROM away_intervals, json_each(blockers_json)
         WHERE away_intervals.id=?1",
    )?;
    let rows = statement.query_map([interval.to_string()], |row| row.get::<_, String>(0))?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(serde_json::from_str::<BlockerSnapshot>(&row?)?);
    }
    tasks
        .into_iter()
        .filter(|task| task.project_id == project)
        .map(|task| {
            let evidence_json = serde_json::to_string(&task.evidence)?;
            Ok(BriefingItem {
                id: format!("blocked/{interval}/{}", task.task_id),
                occurred_at: started_at,
                event: None,
                cursor: start,
                project,
                kind: BriefingKind::Waiting,
                task: Some(task.task_id),
                decision: None,
                run: None,
                summary: Some(briefing_text(&task.title)),
                detail: None,
                reason: Some(briefing_text(&task.blocked_reason)),
                evidence: parse_work_evidence(task.task_id, &evidence_json)?,
            })
        })
        .collect()
}

fn load_work_evidence(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let evidence_byte_limit = i64::try_from(MAX_WORK_EVIDENCE_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let (stored_project, evidence_json): (String, Option<String>) = transaction.query_row(
        "SELECT project_id,
         CASE WHEN length(CAST(evidence_json AS BLOB))<=?2 THEN
                    CASE WHEN json_array_length(evidence_json)<=?3 THEN evidence_json END
                END
         FROM tasks WHERE id=?1",
        params![
            task.to_string(),
            evidence_byte_limit,
            i64::try_from(MAX_BRIEFING_EVIDENCE)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if parse_id::<ProjectId>(&stored_project)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    let evidence_json = evidence_json.ok_or(StoreError::LimitExceeded)?;
    parse_work_evidence(task, &evidence_json)
}

fn parse_work_evidence(task: TaskId, evidence_json: &str) -> Result<Vec<ArtifactRef>, StoreError> {
    if evidence_json.len() > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    let records: Vec<WorkEvidenceRecord> = serde_json::from_str(evidence_json)?;
    if records.len() > MAX_BRIEFING_EVIDENCE {
        return Err(StoreError::LimitExceeded);
    }
    let mut evidence = Vec::new();
    for record in records {
        if record.task != task {
            continue;
        }
        let encoded = serde_json::to_string(&record.artifact)?;
        if encoded.len() > MAX_WORK_EVIDENCE_BYTES || evidence.len() == MAX_BRIEFING_EVIDENCE {
            return Err(StoreError::LimitExceeded);
        }
        evidence.push((encoded, record.artifact));
    }
    evidence.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(evidence.into_iter().map(|(_, artifact)| artifact).collect())
}

fn decision_evidence(pinned: &[ArtifactRef]) -> Result<Vec<ArtifactRef>, StoreError> {
    if pinned.len() > MAX_BRIEFING_EVIDENCE {
        return Err(StoreError::LimitExceeded);
    }
    let bytes = serde_json::to_vec(pinned)?;
    if bytes.len() > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    Ok(pinned.to_vec())
}

fn candidate(
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    evidence: Vec<ArtifactRef>,
) -> Candidate {
    Candidate {
        envelope,
        kind,
        task,
        decision,
        run: None,
        summary: None,
        detail: None,
        reason: None,
        evidence,
    }
}

fn to_i64(cursor: EventCursor) -> Result<i64, StoreError> {
    i64::try_from(cursor.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn decode_briefing_event(
    stored_cursor: i64,
    payload: &str,
    project: hull_core::ProjectId,
) -> Result<EventEnvelope, StoreError> {
    let envelope: EventEnvelope = serde_json::from_str(payload)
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
