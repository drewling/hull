use hull_core::{BriefingItem, BriefingKind, ProjectId, RunId, TaskId};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{PageEntry, cursor::AwayBriefingCursor};
use crate::briefing::{
    BlockerSnapshot, RawDecisionActivity, WorkFact, blocker_reason, briefing_text,
    parse_work_evidence, work_briefing_item,
};
use crate::{StoreError, parse_id, parse_timestamp};

pub(super) struct CandidateQuery<'a> {
    pub(super) interval: hull_core::AwayIntervalId,
    pub(super) projects_json: &'a str,
    pub(super) include_host: bool,
    pub(super) start: i64,
    pub(super) high_water: i64,
    pub(super) cursor: Option<&'a AwayBriefingCursor>,
}

pub(super) struct Candidate {
    pub(super) item_id: String,
    pub(super) occurred_at: String,
    source: String,
    activity_id: Option<i64>,
    project_id: Option<String>,
    reference: Option<String>,
    kind: Option<String>,
    payload_json: Option<String>,
    task_id: Option<String>,
    title: Option<String>,
    reason: Option<String>,
    truncated: Option<bool>,
}

const CANDIDATE_QUERY: &str = "WITH latest_decision AS (
    SELECT a.project_id,a.ref_id,MAX(a.id) AS id
    FROM activity a INDEXED BY activity_by_project_reference
    WHERE (a.project_id IN (SELECT value FROM json_each(?1))
           OR (?2=1 AND a.project_id IS NULL))
      AND a.kind LIKE 'decision_%' AND a.id<=?5
    GROUP BY a.project_id,a.ref_id
), candidates AS (
    SELECT 'activity/'||a.id AS item_id,a.at AS occurred_at,'run' AS source,
           a.id AS activity_id,a.project_id,a.ref_id AS reference,a.kind,
           NULL AS payload_json,r.task_id AS task_id,t.title AS title,
           NULL AS reason,NULL AS truncated
    FROM activity a INDEXED BY activity_by_project_id
    JOIN runs r ON r.id=a.ref_id AND r.project_id=a.project_id
    LEFT JOIN tasks t ON t.id=r.task_id AND t.project_id=a.project_id
    WHERE a.project_id IN (SELECT value FROM json_each(?1))
      AND a.id>?4 AND a.id<=?5
      AND a.kind IN ('run_failed','run_interrupted')
    UNION ALL
    SELECT 'activity/'||a.id,a.at,'work',a.id,a.project_id,a.ref_id,a.kind,
           NULL,NULL,NULL,reason.value,COALESCE(truncated.value,0)
    FROM activity a INDEXED BY activity_by_project_id
    LEFT JOIN json_each(a.summary_json) AS reason ON reason.key='reason'
    LEFT JOIN json_each(a.summary_json) AS truncated ON truncated.key='truncated'
    WHERE a.project_id IN (SELECT value FROM json_each(?1))
      AND a.id>?4 AND a.id<=?5 AND a.kind='work_completed'
    UNION ALL
    SELECT 'activity/'||a.id,a.at,'work',a.id,a.project_id,a.ref_id,a.kind,
           NULL,NULL,NULL,reason.value,COALESCE(truncated.value,0)
    FROM activity a INDEXED BY activity_by_project_id
    LEFT JOIN json_each(a.summary_json) AS reason ON reason.key='reason'
    LEFT JOIN json_each(a.summary_json) AS truncated ON truncated.key='truncated'
    WHERE a.project_id IN (SELECT value FROM json_each(?1))
      AND a.id>?4 AND a.id<=?5 AND a.kind='work_blocked'
      AND NOT EXISTS (
          SELECT 1 FROM activity newer INDEXED BY activity_by_project_reference
          WHERE newer.project_id=a.project_id AND newer.ref_id=a.ref_id
            AND newer.id>a.id AND newer.id<=?5
            AND newer.kind IN ('work_blocked','work_unblocked','work_completed')
      )
    UNION ALL
    SELECT 'activity/'||a.id,a.at,'decision',a.id,a.project_id,a.ref_id,a.kind,
           NULL,NULL,NULL,NULL,NULL
    FROM latest_decision latest
    JOIN activity a ON a.id=latest.id
    WHERE a.kind IN ('decision_opened','decision_routed')
       OR (a.kind='decision_answered' AND a.id>?4)
    UNION ALL
    SELECT 'blocked/'||i.id||'/'||task.value,
           i.started_at,'carry',NULL,project.value,
           task.value,'carry',j.value,NULL,NULL,NULL,NULL
    FROM away_intervals i
    JOIN json_each(CASE WHEN json_array_length(?1)>0 THEN i.blockers_json ELSE '[]' END) j
    JOIN json_each(j.value) AS project ON project.key='project_id'
    JOIN json_each(j.value) AS task ON task.key='task_id'
    WHERE i.id=?3
      AND project.value IN (SELECT value FROM json_each(?1))
      AND NOT EXISTS (
          SELECT 1 FROM activity changed INDEXED BY activity_by_project_reference
          WHERE changed.project_id=project.value
            AND changed.ref_id=task.value
            AND changed.id>?4 AND changed.id<=?5
            AND changed.kind IN ('work_blocked','work_unblocked','work_completed','work_cancelled')
      )
)
SELECT item_id,occurred_at,source,activity_id,project_id,reference,kind,
       payload_json,task_id,title,reason,truncated
FROM candidates
WHERE (?6 IS NULL OR occurred_at<?6 OR (occurred_at=?6 AND item_id<?7))
ORDER BY occurred_at DESC,item_id DESC LIMIT ?8";

pub(super) fn load_candidates(
    transaction: &Transaction<'_>,
    query: &CandidateQuery<'_>,
) -> Result<Vec<Candidate>, StoreError> {
    let mut statement = transaction.prepare(CANDIDATE_QUERY)?;
    let last_at = query.cursor.map(|value| value.last_occurred_at.as_str());
    let last_id = query.cursor.map(|value| value.last_item_id.as_str());
    let rows = statement.query_map(
        params![
            query.projects_json,
            query.include_host,
            query.interval.to_string(),
            query.start,
            query.high_water,
            last_at,
            last_id,
            super::FETCH_SIZE
        ],
        |row| {
            Ok(Candidate {
                item_id: row.get(0)?,
                occurred_at: row.get(1)?,
                source: row.get(2)?,
                activity_id: row.get(3)?,
                project_id: row.get(4)?,
                reference: row.get(5)?,
                kind: row.get(6)?,
                payload_json: row.get(7)?,
                task_id: row.get(8)?,
                title: row.get(9)?,
                reason: row.get(10)?,
                truncated: row.get(11)?,
            })
        },
    )?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

pub(super) fn hydrate_candidate(
    transaction: &Transaction<'_>,
    candidate: Candidate,
    start: i64,
) -> Result<PageEntry, StoreError> {
    match candidate.source.as_str() {
        "carry" => hydrate_carry(candidate).map(PageEntry::Item),
        "run" => hydrate_run(candidate).map(PageEntry::Item),
        "work" => hydrate_work(transaction, candidate).map(PageEntry::Item),
        "decision" => hydrate_decision(transaction, candidate, start),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn hydrate_carry(candidate: Candidate) -> Result<BriefingItem, StoreError> {
    let snapshot: BlockerSnapshot = serde_json::from_str(
        candidate
            .payload_json
            .as_deref()
            .ok_or(StoreError::MalformedRecord)?,
    )?;
    let evidence_json = serde_json::to_string(&snapshot.evidence)?;
    let (preview, truncated) = super::super::blocker_preview(&snapshot.blocked_reason);
    Ok(BriefingItem {
        id: candidate.item_id,
        occurred_at: parse_timestamp(&candidate.occurred_at)?,
        project: Some(snapshot.project_id),
        kind: BriefingKind::Waiting,
        task: Some(snapshot.task_id),
        decision: None,
        run: None,
        summary: Some(briefing_text(&snapshot.title)),
        detail: None,
        reason: Some(blocker_reason(preview, truncated)),
        evidence: parse_work_evidence(snapshot.task_id, &evidence_json)?,
    })
}

fn hydrate_run(candidate: Candidate) -> Result<BriefingItem, StoreError> {
    let kind = match candidate.kind.as_deref() {
        Some("run_failed") => BriefingKind::Failure,
        Some("run_interrupted") => BriefingKind::Interrupted,
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok(BriefingItem {
        id: candidate.item_id,
        occurred_at: parse_timestamp(&candidate.occurred_at)?,
        project: candidate.project_id.as_deref().map(parse_id).transpose()?,
        kind,
        task: candidate.task_id.as_deref().map(parse_id).transpose()?,
        decision: None,
        run: Some(parse_id::<RunId>(
            candidate
                .reference
                .as_deref()
                .ok_or(StoreError::MalformedRecord)?,
        )?),
        summary: candidate.title.as_deref().map(briefing_text),
        detail: None,
        reason: None,
        evidence: Vec::new(),
    })
}

fn hydrate_work(
    transaction: &Transaction<'_>,
    candidate: Candidate,
) -> Result<BriefingItem, StoreError> {
    let project = candidate
        .project_id
        .as_deref()
        .map(parse_id::<ProjectId>)
        .transpose()?
        .ok_or(StoreError::MalformedRecord)?;
    let fact = WorkFact {
        id: candidate.activity_id.ok_or(StoreError::MalformedRecord)?,
        at: candidate.occurred_at,
        kind: candidate.kind.ok_or(StoreError::MalformedRecord)?,
        task: parse_id::<TaskId>(
            candidate
                .reference
                .as_deref()
                .ok_or(StoreError::MalformedRecord)?,
        )?,
        reason: candidate.reason,
        truncated: candidate.truncated.unwrap_or(false),
    };
    work_briefing_item(transaction, project, &fact)
}

fn hydrate_decision(
    transaction: &Transaction<'_>,
    candidate: Candidate,
    start: i64,
) -> Result<PageEntry, StoreError> {
    let project = candidate
        .project_id
        .as_deref()
        .map(parse_id::<ProjectId>)
        .transpose()?;
    let reference = candidate.reference.ok_or(StoreError::MalformedRecord)?;
    let row = transaction
        .query_row(
            "SELECT snapshot_json,answer_command_json FROM decisions
             WHERE project_id IS ?1 AND decision_id=?2",
            params![project.map(|id| id.to_string()), reference],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let (snapshot_json, answer) = row.ok_or(StoreError::MalformedRecord)?;
    Ok(PageEntry::Decision(RawDecisionActivity {
        id: candidate.activity_id.ok_or(StoreError::MalformedRecord)?,
        at: candidate.occurred_at,
        kind: candidate.kind.ok_or(StoreError::MalformedRecord)?,
        reference,
        snapshot_json,
        answer,
        project,
        start,
    }))
}
