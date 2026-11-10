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
    reason = "This projection folds the events used to build one briefing snapshot in cursor order."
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
                state: state @ (RunState::Failed | RunState::Interrupted),
            } => {
                let kind = if *state == RunState::Failed {
                    BriefingKind::Failure
                } else {
                    BriefingKind::Interrupted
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
) -> Result<WorkBriefingContext, StoreError> {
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

type WorkBriefingContext = (Option<String>, Option<String>, Option<String>);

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
