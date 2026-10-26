use std::collections::BTreeMap;

use hull_core::{
    BriefingKind, DecisionId, DecisionState, DomainEvent, EventEnvelope, QueueItemCloseReason,
    RunState, TaskId,
};
use rusqlite::{OptionalExtension, params};

use super::{Candidate, candidate, decision_evidence, load_work_evidence, parse_task};
use crate::StoreError;

#[allow(
    clippy::too_many_lines,
    reason = "This projection keeps event selection and bounded payload decoding together for one briefing snapshot."
)]
pub(super) fn project_events(
    transaction: &rusqlite::Transaction<'_>,
    events: Vec<EventEnvelope>,
) -> Result<Vec<Candidate>, StoreError> {
    let mut blocked: BTreeMap<(TaskId, hull_core::QueueItemId), Candidate> = BTreeMap::new();
    let mut decisions: BTreeMap<DecisionId, Candidate> = BTreeMap::new();
    let mut candidates = Vec::new();
    for envelope in events {
        let project = envelope
            .scope
            .project()
            .ok_or(StoreError::MalformedRecord)?;
        let event = envelope.event.clone();
        match &event {
            DomainEvent::QueueItemClosed {
                task,
                item,
                reason: QueueItemCloseReason::Completed,
                ..
            } => {
                let refs = load_work_evidence(transaction, project, *task, *item, envelope.cursor)?;
                candidates.push(candidate(
                    envelope,
                    BriefingKind::WorkCompleted,
                    Some(*task),
                    None,
                    None,
                    refs,
                ));
                blocked.remove(&(*task, *item));
            }
            DomainEvent::QueueItemClosed { task, item, .. }
            | DomainEvent::ObligationUnblocked { task, item } => {
                blocked.remove(&(*task, *item));
            }
            DomainEvent::ObligationBlocked { task, item, .. } => {
                blocked.insert(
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
                    decisions.insert(
                        request.id,
                        candidate(
                            envelope,
                            BriefingKind::Waiting,
                            request.origin.task,
                            Some(request.id),
                            None,
                            decision_evidence(transaction, project, request.id, &request.evidence)?,
                        ),
                    );
                }
            }
            DomainEvent::DecisionAnswered { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                decisions.remove(&request.id);
                candidates.push(candidate(
                    envelope,
                    BriefingKind::DecisionAnswered,
                    request.origin.task,
                    Some(request.id),
                    None,
                    decision_evidence(transaction, project, request.id, &request.evidence)?,
                ));
            }
            DomainEvent::DecisionCancelled { snapshot, .. } => {
                let request = &snapshot.request;
                if request.scope.project() != project {
                    return Err(StoreError::MalformedRecord);
                }
                decisions.remove(&request.id);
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
                candidates.push(candidate(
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
    }
    candidates.extend(blocked.into_values());
    candidates.extend(decisions.into_values());
    Ok(candidates)
}
