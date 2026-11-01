use std::collections::{BTreeMap, BTreeSet};

use hull_core::tool_activity::{classify_tool_name, classify_tool_outcome};
use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EffectId, EventCursor, EventEnvelope,
    QueueItemCloseReason, RunId, RunState, TaskId, ToolActivityCategory, ToolActivityOutcome,
    ToolActivitySummary,
};
use rusqlite::{OptionalExtension, params};

use super::{Candidate, candidate, decision_evidence, load_work_evidence, parse_task};
use crate::StoreError;

#[allow(
    clippy::too_many_lines,
    reason = "This projection keeps event selection and bounded payload decoding together for one briefing snapshot."
)]
pub(super) struct BriefingProjection {
    start: EventCursor,
    high_water: EventCursor,
    after: EventCursor,
    candidate_limit: usize,
    blocked: BTreeMap<(TaskId, hull_core::QueueItemId), Candidate>,
    decisions: BTreeMap<DecisionId, Candidate>,
    terminal: BTreeMap<EventCursor, Candidate>,
}

impl BriefingProjection {
    pub(super) fn new(
        start: EventCursor,
        high_water: EventCursor,
        after: EventCursor,
        candidate_limit: usize,
    ) -> Self {
        Self {
            start,
            high_water,
            after,
            candidate_limit,
            blocked: BTreeMap::new(),
            decisions: BTreeMap::new(),
            terminal: BTreeMap::new(),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "This streaming dispatcher validates and folds each event variant in cursor order."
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
            DomainEvent::EffectIntent {
                run,
                effect,
                tool_name,
                ..
            } => {
                let (intent_run, category) =
                    load_effect_activity_identity(transaction, project, *effect)?;
                if intent_run != *run || category != classify_tool_name(tool_name) {
                    return Err(StoreError::MalformedRecord);
                }
            }
            DomainEvent::EffectDispatchAdmitted { run, effect, .. } => {
                let (intent_run, _) = load_effect_activity_identity(transaction, project, *effect)?;
                if intent_run != *run {
                    return Err(StoreError::MalformedRecord);
                }
            }
            DomainEvent::EffectSettled { effect, .. } => {
                load_effect_activity_identity(transaction, project, *effect)?;
            }
            DomainEvent::QueueItemClosed {
                task,
                item,
                reason: QueueItemCloseReason::Completed,
                ..
            } => {
                let refs = load_work_evidence(transaction, project, *task, *item, envelope.cursor)?;
                self.push_terminal(candidate(
                    envelope,
                    BriefingKind::WorkCompleted,
                    Some(*task),
                    None,
                    None,
                    refs,
                ));
                self.blocked.remove(&(*task, *item));
            }
            DomainEvent::QueueItemClosed { task, item, .. }
            | DomainEvent::ObligationUnblocked { task, item } => {
                self.blocked.remove(&(*task, *item));
            }
            DomainEvent::ObligationBlocked { task, item, .. } => {
                self.blocked.insert(
                    (*task, *item),
                    candidate(
                        envelope,
                        BriefingKind::Waiting,
                        Some(*task),
                        None,
                        None,
                        Vec::new(),
                    ),
                );
            }
            DomainEvent::DecisionCreated { snapshot }
            | DomainEvent::DecisionRouteAdvanced { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                if request.state == DecisionState::Open {
                    self.decisions.insert(
                        request.id,
                        candidate(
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
                        ),
                    );
                }
            }
            DomainEvent::DecisionAnswered { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                self.decisions.remove(&request.id);
                self.push_terminal(candidate(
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
                ));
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
                state:
                    state @ (RunState::Failed
                    | RunState::Blocked
                    | RunState::Uncertain
                    | RunState::Interrupted),
            } => {
                let kind = if *state == RunState::Failed {
                    BriefingKind::Failure
                } else if *state == RunState::Blocked {
                    BriefingKind::Blocked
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
                self.push_terminal(candidate(
                    envelope,
                    kind,
                    task.map(|task| parse_task(&task)).transpose()?,
                    None,
                    Some(*run),
                    Vec::new(),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Vec<Candidate> {
        let start = self.start;
        let high_water = self.high_water;
        let after = self.after;
        let mut candidates = self.terminal;
        for candidate in self
            .blocked
            .into_values()
            .chain(self.decisions.into_values())
        {
            let cursor = candidate.envelope.cursor;
            if cursor > after && cursor <= high_water {
                insert_earliest(&mut candidates, candidate, self.candidate_limit);
            }
        }
        let candidates: Vec<_> = candidates
            .into_values()
            .filter(|candidate| {
                candidate.kind == BriefingKind::Waiting || candidate.envelope.cursor > start
            })
            .collect();
        candidates
    }

    fn push_terminal(&mut self, candidate: Candidate) {
        let cursor = candidate.envelope.cursor;
        if cursor <= self.after || cursor <= self.start || cursor > self.high_water {
            return;
        }
        insert_earliest(&mut self.terminal, candidate, self.candidate_limit);
    }
}

pub(super) fn attach_tool_activity(
    transaction: &rusqlite::Transaction<'_>,
    projects: &[hull_core::ProjectId],
    start: EventCursor,
    high_water: EventCursor,
    candidates: &mut [Candidate],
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
    let high_water = super::to_i64(high_water)?;
    let max_payload = i64::try_from(super::MAX_EVENT_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;

    for project in projects {
        let mut statement = transaction.prepare(
            "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?4 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC",
        )?;
        let rows = statement.query_map(
            params![project.to_string(), start, high_water, max_payload],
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
                || envelope.scope.project() != Some(*project)
            {
                return Err(StoreError::MalformedRecord);
            }
            match &envelope.event {
                DomainEvent::EffectIntent { run, tool_name, .. } if runs.contains(run) => {
                    push_activity(
                        &mut activity,
                        *run,
                        classify_tool_name(tool_name),
                        ToolActivityOutcome::Admitted,
                    );
                }
                DomainEvent::EffectDispatchAdmitted { run, effect, .. } if runs.contains(run) => {
                    let (effect_run, category) =
                        load_effect_activity_identity(transaction, *project, *effect)?;
                    if effect_run != *run {
                        return Err(StoreError::MalformedRecord);
                    }
                    push_activity(
                        &mut activity,
                        *run,
                        category,
                        ToolActivityOutcome::Dispatched,
                    );
                }
                DomainEvent::EffectSettled { effect, outcome } => {
                    let (run, category) =
                        load_effect_activity_identity(transaction, *project, *effect)?;
                    if runs.contains(&run) {
                        push_activity(&mut activity, run, category, classify_tool_outcome(outcome));
                    }
                }
                DomainEvent::ToolCallNotDispatched {
                    run,
                    category,
                    outcome,
                    ..
                } if runs.contains(run) => {
                    push_activity(&mut activity, *run, *category, (*outcome).into());
                }
                _ => {}
            }
        }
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

fn insert_earliest(
    candidates: &mut BTreeMap<EventCursor, Candidate>,
    candidate: Candidate,
    limit: usize,
) {
    candidates.insert(candidate.envelope.cursor, candidate);
    if candidates.len() > limit
        && let Some((&last, _)) = candidates.last_key_value()
    {
        candidates.remove(&last);
    }
}
