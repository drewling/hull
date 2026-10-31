use std::collections::BTreeMap;

use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EventCursor, EventEnvelope,
    QueueItemCloseReason, RunState, TaskId,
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
        candidates
            .into_values()
            .filter(|candidate| {
                candidate.kind == BriefingKind::Waiting || candidate.envelope.cursor > start
            })
            .collect()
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
