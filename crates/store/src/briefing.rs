use std::collections::{BTreeMap, HashSet};

use hull_core::{
    ArtifactRef, AwayBriefing, AwayBriefingInput, AwayIntervalId, BriefingItem, BriefingKind,
    DecisionId, ProjectId, RunId, TaskId,
};
use rusqlite::{TransactionBehavior, params};

mod paging;
mod projection;

use crate::away::load_presence;
use crate::{
    Store, StoreError, WorkEvidenceRecord, parse_id, work_snapshot::MAX_WORK_EVIDENCE_BYTES,
};

#[derive(serde::Deserialize)]
struct BlockerSnapshot {
    project_id: ProjectId,
    task_id: TaskId,
    title: String,
    blocked_reason: String,
    evidence: serde_json::Value,
}

pub(super) struct RawDecisionActivity {
    pub(super) id: i64,
    pub(super) at: String,
    pub(super) kind: String,
    pub(super) reference: String,
    pub(super) snapshot_json: String,
    pub(super) answer: Option<String>,
    pub(super) project: Option<ProjectId>,
    pub(super) start: i64,
}

const MAX_BRIEFING_TEXT_CHARS: usize = 512;

pub(super) fn blocker_preview(value: &str) -> (String, bool) {
    (
        briefing_text(value),
        value.chars().count() > MAX_BRIEFING_TEXT_CHARS,
    )
}

fn blocker_reason(preview: String, truncated: bool) -> String {
    if truncated {
        format!("{preview} (see the seat transcript for the full text)")
    } else {
        preview
    }
}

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
    /// Reads an activity-derived briefing for the caller-authorized projects.
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    ///
    /// # Errors
    /// Returns an error when authorization, record integrity, or bounds fail.
    pub fn away_briefing(&self, input: AwayBriefingInput) -> Result<AwayBriefing, StoreError> {
        if input.authorized_projects.is_empty() && !input.include_host {
            return Err(StoreError::LimitExceeded);
        }
        let mut projects = input.authorized_projects;
        projects.sort_unstable();
        projects.dedup();

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, interval) = load_presence(&transaction, Some(input.interval))?;
            let interval = interval.ok_or(StoreError::AwayIntervalNotFound)?;
            let mut items = Vec::new();
            let mut carry_in_items = Vec::new();
            let mut changed_tasks = HashSet::new();
            for project in &projects {
                carry_in_items.extend(load_blocked_task_carry_in(
                    &transaction,
                    *project,
                    input.interval,
                    interval.started_at,
                )?);
                items.extend(load_run_activity(&transaction, *project, input.interval)?);
                items.extend(load_decision_activity(
                    &transaction,
                    Some(*project),
                    input.interval,
                )?);
                let (work_items, changed) =
                    load_work_activity(&transaction, *project, input.interval)?;
                items.extend(work_items);
                changed_tasks.extend(changed);
            }
            if input.include_host {
                items.extend(load_decision_activity(&transaction, None, input.interval)?);
            }
            carry_in_items
                .retain(|item| item.task.is_none_or(|task| !changed_tasks.contains(&task)));
            items.extend(carry_in_items);
            items.sort_by(|left, right| {
                (right.occurred_at, &right.id).cmp(&(left.occurred_at, &left.id))
            });
            transaction.commit()?;
            Ok(AwayBriefing {
                interval: input.interval,
                items,
            })
        })
    }
}

fn load_blocked_task_carry_in(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    interval: AwayIntervalId,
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
                project: Some(project),
                kind: BriefingKind::Waiting,
                task: Some(task.task_id),
                decision: None,
                run: None,
                summary: Some(briefing_text(&task.title)),
                detail: None,
                reason: Some({
                    let (preview, truncated) = blocker_preview(&task.blocked_reason);
                    blocker_reason(preview, truncated)
                }),
                evidence: parse_work_evidence(task.task_id, &evidence_json)?,
            })
        })
        .collect()
}

fn activity_window(
    transaction: &rusqlite::Transaction<'_>,
    interval: AwayIntervalId,
) -> Result<(i64, i64), StoreError> {
    let (start, end): (i64, i64) = transaction.query_row(
        "SELECT start_activity_id,COALESCE(end_activity_id,(SELECT COALESCE(MAX(id),0) FROM activity)) FROM away_intervals WHERE id=?1",
        [interval.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if start > end {
        return Err(StoreError::MalformedRecord);
    }
    Ok((start, end))
}

struct WorkFact {
    id: i64,
    at: String,
    kind: String,
    task: TaskId,
    reason: Option<String>,
    truncated: bool,
}

fn work_briefing_item(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    fact: &WorkFact,
) -> Result<BriefingItem, StoreError> {
    let (title, intent, outcome) =
        projection::work_briefing_context(transaction, project, fact.task)?;
    let completed = fact.kind == "work_completed";
    Ok(BriefingItem {
        id: format!("activity/{}", fact.id),
        occurred_at: crate::parse_timestamp(&fact.at)?,
        project: Some(project),
        kind: if completed {
            BriefingKind::WorkCompleted
        } else {
            BriefingKind::Waiting
        },
        task: Some(fact.task),
        decision: None,
        run: None,
        summary: title.as_deref().map(briefing_text),
        detail: if completed {
            outcome.as_deref().map(briefing_text)
        } else {
            None
        },
        reason: if completed {
            intent.as_deref().map(briefing_text)
        } else {
            fact.reason
                .clone()
                .map(|reason| blocker_reason(reason, fact.truncated))
        },
        evidence: if completed {
            load_work_evidence(transaction, project, fact.task)?
        } else {
            Vec::new()
        },
    })
}

fn load_work_activity(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    interval: AwayIntervalId,
) -> Result<(Vec<BriefingItem>, HashSet<TaskId>), StoreError> {
    let (start, end) = activity_window(transaction, interval)?;
    let mut statement = transaction.prepare(
        "SELECT id,at,kind,ref_id,json_extract(summary_json,'$.reason'),COALESCE(json_extract(summary_json,'$.truncated'),0) FROM activity WHERE project_id=?1 AND kind IN ('work_blocked','work_unblocked','work_completed','work_cancelled') AND id>?2 AND id<=?3 ORDER BY id",
    )?;
    let rows = statement.query_map(params![project.to_string(), start, end], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, bool>(5)?,
        ))
    })?;
    let mut blocked = BTreeMap::new();
    let mut changed = HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        let (id, at, kind, task, reason, truncated) = row?;
        let fact = WorkFact {
            id,
            at,
            kind,
            task: parse_id(&task)?,
            reason,
            truncated,
        };
        changed.insert(fact.task);
        match fact.kind.as_str() {
            "work_blocked" => {
                drop(blocked.insert(fact.task, work_briefing_item(transaction, project, &fact)?));
            }
            "work_unblocked" => {
                drop(blocked.remove(&fact.task));
            }
            "work_completed" => {
                drop(blocked.remove(&fact.task));
                items.push(work_briefing_item(transaction, project, &fact)?);
            }
            "work_cancelled" => {}
            _ => return Err(StoreError::MalformedRecord),
        }
    }
    items.extend(blocked.into_values());
    Ok((items, changed))
}

fn load_decision_activity(
    transaction: &rusqlite::Transaction<'_>,
    project: Option<ProjectId>,
    interval: AwayIntervalId,
) -> Result<Vec<BriefingItem>, StoreError> {
    let (start, end) = activity_window(transaction, interval)?;
    let mut statement = transaction.prepare(
        "SELECT a.id,a.at,a.kind,a.ref_id,d.snapshot_json,d.answer_command_json FROM activity a JOIN (SELECT ref_id,MAX(id) AS id FROM activity WHERE project_id IS ?1 AND kind LIKE 'decision_%' AND id<=?2 GROUP BY ref_id) latest ON a.id=latest.id JOIN decisions d ON d.project_id IS a.project_id AND d.decision_id=a.ref_id WHERE a.project_id IS ?1 ORDER BY a.id",
    )?;
    let rows = statement.query_map(params![project.map(|id| id.to_string()), end], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (id, at, kind, reference, snapshot_json, answer) = row?;
        let activity = RawDecisionActivity {
            id,
            at,
            kind,
            reference,
            snapshot_json,
            answer,
            project,
            start,
        };
        if let Some(item) = decision_activity_item(activity)? {
            items.push(item);
        }
    }
    Ok(items)
}

pub(super) fn decision_activity_item(
    activity: RawDecisionActivity,
) -> Result<Option<BriefingItem>, StoreError> {
    let snapshot: hull_core::DecisionSnapshot = serde_json::from_str(&activity.snapshot_json)?;
    let decision = parse_id::<DecisionId>(&activity.reference)?;
    if snapshot.request.scope.project() != activity.project || snapshot.request.id != decision {
        return Err(StoreError::MalformedRecord);
    }
    if activity.kind == "decision_cancelled"
        || (activity.kind == "decision_answered" && activity.id <= activity.start)
    {
        return Ok(None);
    }
    let (kind, detail, reason) = match activity.kind.as_str() {
        "decision_opened" | "decision_routed" => (
            BriefingKind::Waiting,
            None,
            (!snapshot.request.blocked.summary.trim().is_empty())
                .then(|| briefing_text(&snapshot.request.blocked.summary)),
        ),
        "decision_answered" => {
            let answer: crate::AnswerDecisionInput = serde_json::from_str(
                activity
                    .answer
                    .as_deref()
                    .ok_or(StoreError::MalformedRecord)?,
            )?;
            let reason = answer
                .answer
                .note
                .as_deref()
                .filter(|note| !note.trim().is_empty())
                .map(briefing_text);
            (
                BriefingKind::DecisionAnswered,
                projection::answer_detail(&snapshot, &answer.answer),
                reason,
            )
        }
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok(Some(BriefingItem {
        id: format!("activity/{}", activity.id),
        occurred_at: crate::parse_timestamp(&activity.at)?,
        project: activity.project,
        kind,
        task: snapshot.request.origin.task,
        decision: Some(snapshot.request.id),
        run: None,
        summary: Some(briefing_text(&snapshot.request.question)),
        detail,
        reason,
        evidence: decision_evidence(&snapshot.request.evidence)?,
    }))
}

fn load_run_activity(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    interval: AwayIntervalId,
) -> Result<Vec<BriefingItem>, StoreError> {
    let (start, end) = activity_window(transaction, interval)?;
    let mut statement = transaction.prepare(
        "SELECT a.id,a.at,a.kind,a.ref_id,r.task_id,t.title FROM activity a JOIN runs r ON r.id=a.ref_id AND r.project_id=a.project_id LEFT JOIN tasks t ON t.id=r.task_id AND t.project_id=a.project_id WHERE a.project_id=?1 AND a.id>?2 AND a.id<=?3 ORDER BY a.id",
    )?;
    let rows = statement.query_map(params![project.to_string(), start, end], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (id, at, kind, run, task, title) = row?;
        let kind = match kind.as_str() {
            "run_failed" => BriefingKind::Failure,
            "run_interrupted" => BriefingKind::Interrupted,
            _ => return Err(StoreError::MalformedRecord),
        };
        items.push(BriefingItem {
            id: format!("activity/{id}"),
            occurred_at: crate::parse_timestamp(&at)?,
            project: Some(project),
            kind,
            task: task.as_deref().map(parse_id::<TaskId>).transpose()?,
            decision: None,
            run: Some(parse_id::<RunId>(&run)?),
            summary: title.as_deref().map(briefing_text),
            detail: None,
            reason: None,
            evidence: Vec::new(),
        });
    }
    Ok(items)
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
         CASE WHEN length(CAST(evidence_json AS BLOB))<=?2 THEN evidence_json END
         FROM tasks WHERE id=?1",
        params![task.to_string(), evidence_byte_limit],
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
    let mut evidence = Vec::new();
    for record in records {
        if record.task != task {
            continue;
        }
        let encoded = serde_json::to_string(&record.artifact)?;
        if encoded.len() > MAX_WORK_EVIDENCE_BYTES {
            return Err(StoreError::LimitExceeded);
        }
        evidence.push((encoded, record.artifact));
    }
    evidence.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(evidence.into_iter().map(|(_, artifact)| artifact).collect())
}

fn decision_evidence(pinned: &[ArtifactRef]) -> Result<Vec<ArtifactRef>, StoreError> {
    if !hull_core::json_size::serialized_json_fits(pinned, MAX_WORK_EVIDENCE_BYTES)? {
        return Err(StoreError::LimitExceeded);
    }
    let bytes = serde_json::to_vec(pinned)?;
    if bytes.len() > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    Ok(pinned.to_vec())
}

#[cfg(test)]
mod tests;
