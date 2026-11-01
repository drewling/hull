use std::collections::BTreeMap;

use hull_core::tool_activity::{classify_tool_name, classify_tool_outcome};
use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EffectId, EventCursor, EventEnvelope,
    QueueItemCloseReason, RunId, RunState, TaskId, ToolActivityCategory, ToolActivityOutcome,
    ToolActivitySummary,
};
use rusqlite::{OptionalExtension, params};

use super::{Candidate, candidate, decision_evidence, load_work_evidence, parse_task};
use crate::StoreError;

const MAX_ACTIVITY_RUNS: usize = 4096;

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
    effects: BTreeMap<EffectId, (RunId, ToolActivityCategory)>,
    activity: BTreeMap<RunId, BTreeMap<(ToolActivityCategory, ToolActivityOutcome), u32>>,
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
            effects: BTreeMap::new(),
            activity: BTreeMap::new(),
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
                let category = classify_tool_name(tool_name);
                if self.effects.insert(*effect, (*run, category)).is_some() {
                    return Err(StoreError::MalformedRecord);
                }
                if event_cursor > self.start {
                    self.push_activity(*run, category, ToolActivityOutcome::Admitted)?;
                }
            }
            DomainEvent::EffectDispatchAdmitted { run, effect, .. } => {
                let (intent_run, category) = self
                    .effects
                    .get(effect)
                    .copied()
                    .ok_or(StoreError::MalformedRecord)?;
                if intent_run != *run {
                    return Err(StoreError::MalformedRecord);
                }
                if event_cursor > self.start {
                    self.push_activity(*run, category, ToolActivityOutcome::Dispatched)?;
                }
            }
            DomainEvent::EffectSettled { effect, outcome } => {
                let (run, category) = self
                    .effects
                    .remove(effect)
                    .ok_or(StoreError::MalformedRecord)?;
                if event_cursor > self.start {
                    self.push_activity(run, category, classify_tool_outcome(outcome))?;
                }
            }
            DomainEvent::ToolCallNotDispatched {
                run,
                category,
                outcome,
                ..
            } => {
                if event_cursor > self.start {
                    self.push_activity(*run, *category, (*outcome).into())?;
                }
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
        let activity = self.activity;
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
        let mut candidates: Vec<_> = candidates
            .into_values()
            .filter(|candidate| {
                candidate.kind == BriefingKind::Waiting || candidate.envelope.cursor > start
            })
            .collect();
        for candidate in &mut candidates {
            if let Some(run) = candidate.run {
                candidate.tool_activity = activity
                    .get(&run)
                    .into_iter()
                    .flat_map(|counts| counts.iter())
                    .map(|((category, outcome), count)| ToolActivitySummary {
                        category: *category,
                        outcome: *outcome,
                        count: *count,
                    })
                    .collect();
            }
        }
        candidates
    }

    fn push_activity(
        &mut self,
        run: RunId,
        category: ToolActivityCategory,
        outcome: ToolActivityOutcome,
    ) -> Result<(), StoreError> {
        if !self.activity.contains_key(&run) && self.activity.len() >= MAX_ACTIVITY_RUNS {
            return Err(StoreError::LimitExceeded);
        }
        let count = self
            .activity
            .entry(run)
            .or_default()
            .entry((category, outcome))
            .or_default();
        *count = count.saturating_add(1);
        Ok(())
    }

    fn push_terminal(&mut self, candidate: Candidate) {
        let cursor = candidate.envelope.cursor;
        if cursor <= self.after || cursor <= self.start || cursor > self.high_water {
            return;
        }
        insert_earliest(&mut self.terminal, candidate, self.candidate_limit);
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
