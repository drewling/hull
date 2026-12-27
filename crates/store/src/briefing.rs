use hull_core::{
    ArtifactRef, AwayBriefing, AwayBriefingInput, AwayBriefingPageInput, BriefingItem,
    BriefingKind, BriefingSeat, DecisionId, DecisionSnapshot, ProjectId, TaskId,
};
use rusqlite::Transaction;

mod paging;
mod projection;

use crate::away::load_presence;
use crate::{
    Store, StoreError, WorkEvidenceRecord, parse_id, parse_timestamp,
    work_snapshot::MAX_WORK_EVIDENCE_BYTES,
};

#[derive(serde::Deserialize)]
pub(super) struct BlockerSnapshot {
    pub(super) project_id: ProjectId,
    pub(super) task_id: TaskId,
    pub(super) title: String,
    pub(super) blocked_reason: String,
    pub(super) evidence: serde_json::Value,
}

pub(super) struct RawDecisionActivity {
    pub(super) id: i64,
    pub(super) at: String,
    pub(super) kind: String,
    pub(super) reference: String,
    pub(super) snapshot: Box<DecisionSnapshot>,
    pub(super) answer: Option<String>,
    pub(super) seat: Option<BriefingSeat>,
    pub(super) project: Option<ProjectId>,
    pub(super) start: i64,
}

pub(super) struct WorkFact {
    pub(super) id: i64,
    pub(super) at: String,
    pub(super) kind: String,
    pub(super) task: TaskId,
    pub(super) reason: Option<String>,
    pub(super) truncated: bool,
    pub(super) seat: Option<BriefingSeat>,
}

const MAX_BRIEFING_TEXT_CHARS: usize = 512;

pub(super) fn blocker_preview(value: &str) -> (String, bool) {
    (
        briefing_text(value),
        value.chars().count() > MAX_BRIEFING_TEXT_CHARS,
    )
}

pub(super) fn blocker_reason(preview: String, truncated: bool) -> String {
    if truncated {
        format!("{preview} (see the seat transcript for the full text)")
    } else {
        preview
    }
}

/// A Markdown report bounded like other briefing text, but cut between lines so a value or
/// table cell is never shown half written.
pub(super) fn report_preview(value: &str) -> String {
    let Some((end, next)) = value.char_indices().nth(MAX_BRIEFING_TEXT_CHARS) else {
        return value.to_owned();
    };
    let lines = value.get(..end).and_then(|head| {
        if next == '\n' {
            Some(head)
        } else {
            head.rsplit_once('\n').map(|(lines, _)| lines)
        }
    });
    match lines.map(str::trim_end) {
        // A blank line first, or the ellipsis would become another table row.
        Some(lines) if !lines.is_empty() => format!("{lines}\n\n…"),
        _ => briefing_text(value),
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
    /// Reads the local user's briefing, including Hull chat and every recorded project.
    ///
    /// # Errors
    /// Returns an error when the project scope or briefing cannot be read.
    pub fn local_user_away_briefing(
        &self,
        interval: hull_core::AwayIntervalId,
    ) -> Result<AwayBriefing, StoreError> {
        self.away_briefing(self.local_user_briefing_input(interval)?)
    }

    /// Reads one page for the local user, reauthorizing the project scope on every request.
    ///
    /// # Errors
    /// Returns an error when the scope, cursor, or briefing cannot be read.
    pub fn local_user_away_briefing_page(
        &self,
        interval: hull_core::AwayIntervalId,
        cursor: Option<String>,
    ) -> Result<hull_core::AwayBriefingPage, StoreError> {
        self.away_briefing_page(AwayBriefingPageInput {
            briefing: self.local_user_briefing_input(interval)?,
            cursor,
        })
    }

    fn local_user_briefing_input(
        &self,
        interval: hull_core::AwayIntervalId,
    ) -> Result<AwayBriefingInput, StoreError> {
        let authorized_projects = self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id FROM projects")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.map(|id| parse_id::<ProjectId>(&id?))
                .collect::<Result<Vec<_>, _>>()
        })?;
        Ok(AwayBriefingInput {
            interval,
            authorized_projects,
            include_host: true,
        })
    }

    /// Reads an activity-derived briefing for the caller-authorized projects.
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    ///
    /// # Errors
    /// Returns an error when authorization, record integrity, or bounds fail.
    pub fn away_briefing(&self, input: AwayBriefingInput) -> Result<AwayBriefing, StoreError> {
        let AwayBriefingInput {
            interval,
            authorized_projects,
            include_host,
        } = input;
        let mut cursor = None;
        let mut items = Vec::new();
        loop {
            let page = self.away_briefing_page(AwayBriefingPageInput {
                briefing: AwayBriefingInput {
                    interval,
                    authorized_projects: authorized_projects.clone(),
                    include_host,
                },
                cursor,
            })?;
            items.extend(page.items);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(AwayBriefing { interval, items })
    }
}

pub(super) fn work_briefing_item(
    transaction: &Transaction<'_>,
    project: ProjectId,
    fact: &WorkFact,
) -> Result<BriefingItem, StoreError> {
    let (title, intent, outcome) =
        projection::work_briefing_context(transaction, project, fact.task)?;
    let completed = fact.kind == "work_completed";
    Ok(BriefingItem {
        id: format!("activity/{}", fact.id),
        occurred_at: parse_timestamp(&fact.at)?,
        project: Some(project),
        kind: if completed {
            BriefingKind::WorkCompleted
        } else {
            BriefingKind::Waiting
        },
        task: Some(fact.task),
        decision: None,
        run: None,
        seat: fact.seat.clone(),
        summary: title.as_deref().map(briefing_text),
        detail: if completed {
            outcome.as_deref().map(report_preview)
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
            crate::work_snapshot::evidence_artifacts(
                fact.task,
                crate::work_snapshot::load_evidence_for_project(transaction, project, fact.task)?,
            )?
        } else {
            Vec::new()
        },
    })
}

pub(super) fn decision_activity_item(
    activity: &RawDecisionActivity,
) -> Result<Option<BriefingItem>, StoreError> {
    let snapshot = &activity.snapshot;
    let decision = parse_id::<DecisionId>(&activity.reference)?;
    if snapshot.request.scope.project() != activity.project || snapshot.request.id != decision {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    if activity.kind == "decision_cancelled"
        || (activity.kind == "decision_answered" && activity.id <= activity.start)
    {
        return Ok(None);
    }
    let (kind, detail, reason) = match activity.kind.as_str() {
        "decision_opened" => (
            BriefingKind::Waiting,
            None,
            (!snapshot.request.blocked.summary.trim().is_empty())
                .then(|| briefing_text(&snapshot.request.blocked.summary)),
        ),
        "decision_answered" => {
            let answer: crate::AnswerDecisionInput =
                serde_json::from_str(activity.answer.as_deref().ok_or(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                )?)?;
            let reason = answer
                .answer
                .note
                .as_deref()
                .filter(|note| !note.trim().is_empty())
                .map(briefing_text);
            (
                BriefingKind::DecisionAnswered,
                projection::answer_detail(snapshot, &answer.answer),
                reason,
            )
        }
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    Ok(Some(BriefingItem {
        id: format!("activity/{}", activity.id),
        occurred_at: parse_timestamp(&activity.at)?,
        project: activity.project,
        kind,
        task: snapshot.request.origin.task,
        decision: Some(snapshot.request.id),
        run: None,
        seat: activity.seat.clone(),
        summary: Some(briefing_text(&snapshot.request.question)),
        detail,
        reason,
        evidence: decision_evidence(&snapshot.request.evidence)?,
    }))
}

pub(super) fn parse_work_evidence(
    task: TaskId,
    evidence_json: &str,
) -> Result<Vec<ArtifactRef>, StoreError> {
    if evidence_json.len() > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let records: Vec<WorkEvidenceRecord> = serde_json::from_str(evidence_json)?;
    crate::work_snapshot::evidence_artifacts(task, records)
}

fn decision_evidence(pinned: &[ArtifactRef]) -> Result<Vec<ArtifactRef>, StoreError> {
    if !hull_core::json_size::serialized_json_fits(pinned, MAX_WORK_EVIDENCE_BYTES)? {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    let bytes = serde_json::to_vec(pinned)?;
    if bytes.len() > MAX_WORK_EVIDENCE_BYTES {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    Ok(pinned.to_vec())
}

#[cfg(test)]
mod tests;
