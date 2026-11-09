use std::collections::{BTreeMap, BTreeSet};

use hull_core::tool_activity::{classify_tool_name, classify_tool_outcome};
use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EffectId, EventCursor, EventEnvelope,
    QueueItemCloseReason, RunId, RunState, TaskId, ToolActivityCategory, ToolActivityOutcome,
    ToolActivitySummary,
};
use rusqlite::{OptionalExtension, params};

use super::{
    Candidate, briefing_text, candidate, decision_evidence, load_work_evidence, parse_task,
};
use crate::StoreError;

#[allow(
    clippy::too_many_lines,
    reason = "This projection keeps event selection and bounded payload decoding together for one briefing snapshot."
)]
pub(super) struct BriefingProjection {
    start: EventCursor,
    blocked: BTreeMap<(TaskId, hull_core::QueueItemId), Candidate>,
    decisions: BTreeMap<DecisionId, Candidate>,
    terminal: BTreeMap<EventCursor, Candidate>,
}

impl BriefingProjection {
    pub(super) fn new(start: EventCursor) -> Self {
        Self {
            start,
            blocked: BTreeMap::new(),
            decisions: BTreeMap::new(),
            terminal: BTreeMap::new(),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "This cursor-ordered dispatcher folds events used to build one briefing snapshot."
    )]
    pub(super) fn push(
        &mut self,
        transaction: &rusqlite::Transaction<'_>,
        envelope: EventEnvelope,
    ) -> Result<(), StoreError> {
        let project = envelope
            .scope
            .project()
            .ok_or(StoreError::MalformedRecord)?;
        let event_cursor = envelope.cursor;
        let event = envelope.event.clone();
        match &event {
            DomainEvent::QueueItemClosed {
                task,
                item: queue_item,
                reason: QueueItemCloseReason::Completed,
                ..
            } => {
                let refs =
                    load_work_evidence(transaction, project, *task, *queue_item, envelope.cursor)?;
                let (title, intent, outcome) =
                    work_briefing_context(transaction, project, *task, *queue_item)?;
                let mut item = candidate(
                    envelope,
                    BriefingKind::WorkCompleted,
                    Some(*task),
                    None,
                    None,
                    refs,
                );
                item.summary = title.as_deref().map(briefing_text);
                item.detail = outcome.as_deref().map(briefing_text);
                item.reason = intent.as_deref().map(briefing_text);
                self.push_terminal(item);
                self.blocked.remove(&(*task, *queue_item));
            }
            DomainEvent::QueueItemClosed { task, item, .. }
            | DomainEvent::ObligationUnblocked { task, item } => {
                self.blocked.remove(&(*task, *item));
            }
            DomainEvent::ObligationBlocked { task, item, reason } => {
                let mut blocked = candidate(
                    envelope,
                    BriefingKind::Waiting,
                    Some(*task),
                    None,
                    None,
                    Vec::new(),
                );
                blocked.summary = task_title(transaction, project, *task)?
                    .as_deref()
                    .map(briefing_text);
                blocked.reason = Some(briefing_text(reason));
                self.blocked.insert((*task, *item), blocked);
            }
            DomainEvent::DecisionCreated { snapshot }
            | DomainEvent::DecisionRouteAdvanced { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                if request.state == DecisionState::Open {
                    let mut decision = candidate(
                        envelope,
                        BriefingKind::Waiting,
                        request.origin.task,
                        Some(request.id),
                        None,
                        decision_evidence(
                            transaction,
                            project,
                            request.id,
                            event_cursor,
                            &request.evidence,
                        )?,
                    );
                    decision.summary = Some(briefing_text(&request.question));
                    decision.reason = (!request.blocked.summary.trim().is_empty())
                        .then(|| briefing_text(&request.blocked.summary));
                    self.decisions.insert(request.id, decision);
                }
            }
            DomainEvent::DecisionAnswered { snapshot, answer } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                self.decisions.remove(&request.id);
                let mut decision = candidate(
                    envelope,
                    BriefingKind::DecisionAnswered,
                    request.origin.task,
                    Some(request.id),
                    None,
                    decision_evidence(
                        transaction,
                        project,
                        request.id,
                        event_cursor,
                        &request.evidence,
                    )?,
                );
                decision.summary = Some(briefing_text(&request.question));
                decision.detail = answer_detail(snapshot, answer);
                decision.reason = answer
                    .note
                    .as_deref()
                    .filter(|note| !note.trim().is_empty())
                    .map(briefing_text);
                self.push_terminal(decision);
            }
            DomainEvent::DecisionCancelled { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                self.decisions.remove(&request.id);
            }
            DomainEvent::RunTransitioned {
                run,
                state: state @ (RunState::Failed | RunState::Uncertain | RunState::Interrupted),
            } => {
                let kind = if *state == RunState::Failed {
                    BriefingKind::Failure
                } else {
                    BriefingKind::Uncertain
                };
                let task: Option<String> = transaction
                    .query_row(
                        "SELECT task_id FROM runs WHERE id=?1 AND project_id=?2",
                        params![run.to_string(), project.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                let task_id = task.as_deref().map(parse_task).transpose()?;
                let summary = task_id
                    .map(|task| task_title(transaction, project, task))
                    .transpose()?
                    .flatten()
                    .as_deref()
                    .map(briefing_text);
                let mut activity = candidate(envelope, kind, task_id, None, Some(*run), Vec::new());
                activity.summary = summary;
                self.push_terminal(activity);
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Vec<Candidate> {
        let mut candidates = self.terminal;
        candidates.extend(
            self.blocked
                .into_values()
                .chain(self.decisions.into_values())
                .map(|candidate| (candidate.envelope.cursor, candidate)),
        );
        candidates.into_values().rev().collect()
    }

    fn push_terminal(&mut self, candidate: Candidate) {
        let cursor = candidate.envelope.cursor;
        if cursor <= self.start {
            return;
        }
        self.terminal.insert(cursor, candidate);
    }
}

fn task_title(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
) -> Result<Option<String>, StoreError> {
    transaction
        .query_row(
            "SELECT title FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(StoreError::from)
}

fn work_briefing_context(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
    item: hull_core::QueueItemId,
) -> Result<(Option<String>, Option<String>, Option<String>), StoreError> {
    transaction
        .query_row(
            "SELECT t.title,i.outcome,o.result
             FROM tasks t
             LEFT JOIN work_intents i ON i.task_id=t.id
             LEFT JOIN work_outcomes o ON o.task_id=t.id AND o.source_item_id=?2
             WHERE t.id=?1 AND t.project_id=?3",
            params![task.to_string(), item.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map(Option::unwrap_or_default)
        .map_err(StoreError::from)
}

fn answer_detail(
    snapshot: &hull_core::DecisionSnapshot,
    answer: &hull_core::DecisionAnswer,
) -> Option<String> {
    let option = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option)
        .map(|option| option.label.clone());
    let response = match &answer.payload {
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Text(value),
        } => Some(value.clone()),
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Count(value),
        } => Some(value.to_string()),
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Scope(value),
        } => Some(format!("{value:?}")),
        hull_core::DecisionResponsePayload::ResolveBlock { answer } => Some(answer.clone()),
        hull_core::DecisionResponsePayload::Reject { reason } => reason.clone(),
        hull_core::DecisionResponsePayload::Approve => Some("Approved".to_owned()),
        hull_core::DecisionResponsePayload::Defer { until } => {
            until.map(|until| format!("Deferred until {}", until.as_utc().to_rfc3339()))
        }
    };
    let mut unique = Vec::new();
    for part in option
        .into_iter()
        .chain(response)
        .filter(|part| !part.trim().is_empty())
    {
        if !unique.contains(&part) {
            unique.push(part);
        }
    }
    (!unique.is_empty()).then(|| briefing_text(&unique.join(" · ")))
}

pub(super) fn attach_tool_activity(
    transaction: &rusqlite::Transaction<'_>,
    projects: &[hull_core::ProjectId],
    start: EventCursor,
    high_water: EventCursor,
    candidates: &mut [Candidate],
    incomplete: Option<&super::BriefingIncomplete>,
) -> Result<(), StoreError> {
    let runs: BTreeSet<_> = candidates
        .iter()
        .filter_map(|candidate| candidate.run)
        .collect();
    if runs.is_empty() {
        return Ok(());
    }
    let mut activity: BTreeMap<RunId, BTreeMap<(ToolActivityCategory, ToolActivityOutcome), u32>> =
        runs.iter().map(|run| (*run, BTreeMap::new())).collect();
    let start = super::to_i64(start)?;
    let max_payload = i64::try_from(super::MAX_EVENT_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;

    for project in projects {
        let project_high_water = match incomplete {
            Some(incomplete) if incomplete.blocked_project == *project => {
                incomplete.blocker_project_scanned_through
            }
            Some(incomplete) if incomplete.fully_scanned_projects.contains(project) => {
                Some(high_water)
            }
            Some(_) => None,
            None => Some(high_water),
        };
        let Some(project_high_water) = project_high_water else {
            continue;
        };
        scan_project_activity(
            transaction,
            *project,
            start,
            project_high_water,
            max_payload,
            &runs,
            &mut activity,
        )?;
    }

    for candidate in candidates {
        if let Some(counts) = candidate.run.and_then(|run| activity.get(&run)) {
            candidate.tool_activity = counts
                .iter()
                .map(|((category, outcome), count)| ToolActivitySummary {
                    category: *category,
                    outcome: *outcome,
                    count: *count,
                })
                .collect();
        }
    }
    Ok(())
}

fn scan_project_activity(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    start: i64,
    project_high_water: EventCursor,
    max_payload: i64,
    runs: &BTreeSet<RunId>,
    activity: &mut BTreeMap<RunId, BTreeMap<(ToolActivityCategory, ToolActivityOutcome), u32>>,
) -> Result<(), StoreError> {
    let project_high_water = super::to_i64(project_high_water)?;
    let mut statement = transaction.prepare(
        "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?4 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC",
    )?;
    let rows = statement.query_map(
        params![project.to_string(), start, project_high_water, max_payload],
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
        if usize::try_from(payload_bytes)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
            > super::MAX_EVENT_PAYLOAD_BYTES
        {
            return Err(StoreError::LimitExceeded);
        }
        let payload = payload.ok_or(StoreError::LimitExceeded)?;
        let envelope: EventEnvelope = serde_json::from_str(&payload)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        if u64::try_from(stored_cursor)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
            != envelope.cursor.get()
            || envelope.scope.project() != Some(project)
        {
            return Err(StoreError::MalformedRecord);
        }
        match &envelope.event {
            DomainEvent::EffectIntent { run, tool_name, .. } if runs.contains(run) => {
                push_activity(
                    activity,
                    *run,
                    classify_tool_name(tool_name),
                    ToolActivityOutcome::Admitted,
                );
            }
            DomainEvent::EffectDispatchAdmitted { run, effect, .. } if runs.contains(run) => {
                let (effect_run, category) =
                    load_effect_activity_identity(transaction, project, *effect)?;
                if effect_run != *run {
                    return Err(StoreError::MalformedRecord);
                }
                push_activity(activity, *run, category, ToolActivityOutcome::Dispatched);
            }
            DomainEvent::EffectSettled { effect, outcome } => {
                let (run, category) = load_effect_activity_identity(transaction, project, *effect)?;
                if runs.contains(&run) {
                    push_activity(activity, run, category, classify_tool_outcome(outcome));
                }
            }
            DomainEvent::ToolCallNotDispatched {
                run,
                category,
                outcome,
                ..
            } if runs.contains(run) => {
                push_activity(activity, *run, *category, (*outcome).into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn load_effect_activity_identity(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    effect: EffectId,
) -> Result<(RunId, ToolActivityCategory), StoreError> {
    let identity: Option<(String, String)> = transaction
        .query_row(
            "SELECT e.run_id,e.tool_name FROM effects e JOIN runs r ON r.id=e.run_id WHERE e.effect_id=?1 AND r.project_id=?2",
            params![effect.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (run, tool_name) = identity.ok_or(StoreError::MalformedRecord)?;
    let run: RunId = serde_json::from_str(&format!("\"{run}\""))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok((run, classify_tool_name(&tool_name)))
}

fn push_activity(
    activity: &mut BTreeMap<RunId, BTreeMap<(ToolActivityCategory, ToolActivityOutcome), u32>>,
    run: RunId,
    category: ToolActivityCategory,
    outcome: ToolActivityOutcome,
) {
    if let Some(count) = activity
        .get_mut(&run)
        .and_then(|counts| counts.get_mut(&(category, outcome)))
    {
        *count = count.saturating_add(1);
    } else if let Some(counts) = activity.get_mut(&run) {
        counts.insert((category, outcome), 1);
    }
}
