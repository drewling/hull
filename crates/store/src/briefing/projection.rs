use std::collections::BTreeMap;

use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EventCursor, EventEnvelope,
    QueueItemCloseReason, RunState, TaskId,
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
    high_water: EventCursor,
    after: EventCursor,
    candidate_limit: usize,
    blocked: BTreeMap<(TaskId, hull_core::QueueItemId), Candidate>,
    decisions: BTreeMap<DecisionId, Candidate>,
    terminal: BTreeMap<EventCursor, Candidate>,
    task_titles: BTreeMap<TaskId, String>,
    work_intents: BTreeMap<TaskId, String>,
    work_outcomes: BTreeMap<(TaskId, hull_core::QueueItemId), String>,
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
            task_titles: BTreeMap::new(),
            work_intents: BTreeMap::new(),
            work_outcomes: BTreeMap::new(),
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
            DomainEvent::TaskCreated { task, title } => {
                self.task_titles.insert(*task, briefing_text(title));
            }
            DomainEvent::WorkIntentRecorded { task, outcome, .. } => {
                self.work_intents.insert(*task, briefing_text(outcome));
            }
            DomainEvent::WorkOutcomeDeclared {
                task, item, result, ..
            } => {
                self.work_outcomes
                    .insert((*task, *item), briefing_text(result));
            }
            DomainEvent::QueueItemClosed {
                task,
                item: queue_item,
                reason: QueueItemCloseReason::Completed,
                ..
            } => {
                let refs =
                    load_work_evidence(transaction, project, *task, *queue_item, envelope.cursor)?;
                let mut item = candidate(
                    envelope,
                    BriefingKind::WorkCompleted,
                    Some(*task),
                    None,
                    None,
                    refs,
                );
                item.summary = self.task_titles.get(task).cloned();
                item.detail = self
                    .work_outcomes
                    .remove(&(*task, *queue_item))
                    .or_else(|| self.work_intents.get(task).cloned());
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
                blocked.summary = self.task_titles.get(task).cloned();
                blocked.detail = Some(briefing_text(reason));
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
                    decision.detail = (!request.blocked.summary.trim().is_empty())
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
                let task_id = task.as_deref().map(parse_task).transpose()?;
                let summary = task_id
                    .as_ref()
                    .and_then(|task| self.task_titles.get(task).cloned());
                let mut activity = candidate(envelope, kind, task_id, None, Some(*run), Vec::new());
                activity.summary = summary;
                self.push_terminal(activity);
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
        .chain(answer.note.clone())
        .filter(|part| !part.trim().is_empty())
    {
        if !unique.contains(&part) {
            unique.push(part);
        }
    }
    (!unique.is_empty()).then(|| briefing_text(&unique.join(" · ")))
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
