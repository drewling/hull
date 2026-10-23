use hull_core::{
    Actor, ArtifactRef, BriefingCursor, BriefingItem, BriefingKind, BriefingPage,
    BriefingPageInput, DecisionId, DecisionState, DomainEvent, EventCursor, EventEnvelope,
    JournalScope, QueueItemCloseReason, RunId, RunState, TaskId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};

use crate::away::load_presence;
use crate::{Store, StoreError, current_cursor};

const BRIEFING_CURSOR_SCHEMA: u32 = 1;
const MAX_AUTHORIZED_PROJECTS: usize = 128;
const MAX_BRIEFING_PAGE_LIMIT: usize = 100;
const MAX_BRIEFING_EVIDENCE: usize = 32;
const MAX_BRIEFING_CURSOR_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct BriefingCursorClaims {
    schema: u32,
    interval: hull_core::AwayIntervalId,
    actor: Actor,
    projects: Vec<hull_core::ProjectId>,
    start_cursor: EventCursor,
    high_water: EventCursor,
    last_cursor: EventCursor,
}

#[derive(Clone)]
struct Candidate {
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    run: Option<RunId>,
    evidence: Vec<ArtifactRef>,
}

impl Store {
    /// Reads a stable, bounded event-derived briefing page for the caller-authorized projects.
    pub fn briefing_page(&self, input: BriefingPageInput) -> Result<BriefingPage, StoreError> {
        if input.actor != Actor::User {
            return Err(StoreError::PresenceNotAuthorized);
        }
        if input.limit == 0
            || input.limit > MAX_BRIEFING_PAGE_LIMIT
            || input.authorized_projects.len() > MAX_AUTHORIZED_PROJECTS
        {
            return Err(StoreError::LimitExceeded);
        }
        let mut projects = input.authorized_projects.clone();
        projects.sort_unstable();
        projects.dedup();

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, intervals) = load_presence(&transaction)?;
            let interval = intervals.iter().find(|interval| interval.id == input.interval)
                .ok_or(StoreError::AwayIntervalNotFound)?;
            let committed = current_cursor(&transaction)?;
            let start = interval.start_cursor;
            let high_water = interval.ended.as_ref().map_or(committed, |end| end.end_cursor);
            let (after, high_water) = match input.cursor.as_ref() {
                Some(cursor) => {
                    let claims = decode_page_cursor(cursor)?;
                    if claims.schema != BRIEFING_CURSOR_SCHEMA || claims.interval != input.interval
                        || claims.actor != input.actor || claims.projects != projects
                        || claims.start_cursor != start
                        || claims.last_cursor < start || claims.last_cursor > claims.high_water
                        || claims.high_water > committed || claims.high_water < start
                        || interval.ended.as_ref().is_some_and(|end| claims.high_water != end.end_cursor)
                    {
                        return Err(StoreError::InvalidBriefingCursor);
                    }
                    (claims.last_cursor, claims.high_water)
                }
                None => (start, high_water),
            };

            let authorized: BTreeSet<_> = projects.iter().copied().collect();
            let mut events = Vec::new();
            {
                let mut statement = transaction.prepare(
                    "SELECT cursor,project_id,payload FROM events WHERE cursor>?1 AND cursor<=?2 ORDER BY cursor ASC",
                )?;
                let rows = statement.query_map(params![to_i64(start)?, to_i64(high_water)?], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, String>(2)?))
                })?;
                for row in rows {
                    let (stored_cursor, project_id, payload) = row?;
                    let envelope: EventEnvelope = serde_json::from_str(&payload)
                        .map_err(|_| StoreError::MalformedRecord)?;
                    if u64::try_from(stored_cursor).map_err(|_| StoreError::MalformedRecord)? != envelope.cursor.get() {
                        return Err(StoreError::MalformedRecord);
                    }
                    let Some(project) = envelope.scope.project() else {
                        if project_id.is_some() { return Err(StoreError::MalformedRecord); }
                        continue;
                    };
                    if project_id.as_deref() != Some(project.to_string().as_str()) {
                        return Err(StoreError::MalformedRecord);
                    }
                    if authorized.contains(&project) {
                        events.push(envelope);
                    }
                }
            }

            let candidates = project_events(&transaction, events)?;
            let mut candidates: Vec<_> = candidates.into_iter()
                .filter(|candidate| candidate.envelope.cursor > after && candidate.envelope.cursor <= high_water)
                .collect();
            candidates.sort_by_key(|candidate| candidate.envelope.cursor);
            let has_more = candidates.len() > input.limit;
            candidates.truncate(input.limit);
            for candidate in &candidates {
                if candidate.evidence.len() > MAX_BRIEFING_EVIDENCE {
                    return Err(StoreError::LimitExceeded);
                }
            }
            let next = if has_more {
                let last_cursor = candidates.last().ok_or(StoreError::MalformedRecord)?.envelope.cursor;
                Some(encode_page_cursor(&BriefingCursorClaims {
                    schema: BRIEFING_CURSOR_SCHEMA,
                    interval: input.interval,
                    actor: input.actor,
                    projects,
                    start_cursor: start,
                    high_water,
                    last_cursor,
                })?)
            } else { None };
            let items = candidates.into_iter().map(|candidate| {
                let project = candidate.envelope.scope.project().ok_or(StoreError::MalformedRecord)?;
                Ok(BriefingItem {
                    event: candidate.envelope.id,
                    cursor: candidate.envelope.cursor,
                    project,
                    kind: candidate.kind,
                    task: candidate.task,
                    decision: candidate.decision,
                    run: candidate.run,
                    evidence: candidate.evidence,
                })
            }).collect::<Result<Vec<_>, StoreError>>()?;
            transaction.commit()?;
            Ok(BriefingPage { interval: input.interval, high_water, items, next })
        })
    }
}

fn project_events(
    transaction: &rusqlite::Transaction<'_>,
    events: Vec<EventEnvelope>,
) -> Result<Vec<Candidate>, StoreError> {
    let mut evidence: BTreeMap<(TaskId, hull_core::QueueItemId), Vec<ArtifactRef>> =
        BTreeMap::new();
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
            DomainEvent::WorkEvidenceAttached {
                task,
                item,
                artifact,
            } => {
                evidence
                    .entry((*task, *item))
                    .or_default()
                    .push(artifact.clone());
            }
            DomainEvent::QueueItemClosed {
                task,
                item,
                reason: QueueItemCloseReason::Completed,
                ..
            } => {
                let refs = evidence.get(&(*task, *item)).cloned().unwrap_or_default();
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
            DomainEvent::QueueItemClosed { task, item, .. } => {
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
            DomainEvent::ObligationUnblocked { task, item } => {
                blocked.remove(&(*task, *item));
            }
            DomainEvent::DecisionCreated { snapshot } => {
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
                            request.evidence.clone(),
                        ),
                    );
                }
            }
            DomainEvent::DecisionRouteAdvanced { snapshot, .. } => {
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
                            request.evidence.clone(),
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
                    request.evidence.clone(),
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

fn candidate(
    envelope: EventEnvelope,
    kind: BriefingKind,
    task: Option<TaskId>,
    decision: Option<DecisionId>,
    run: Option<RunId>,
    evidence: Vec<ArtifactRef>,
) -> Candidate {
    Candidate {
        envelope,
        kind,
        task,
        decision,
        run,
        evidence,
    }
}

fn encode_page_cursor(claims: &BriefingCursorClaims) -> Result<BriefingCursor, StoreError> {
    let encoded = serde_json::to_string(claims)?;
    if encoded.len() > MAX_BRIEFING_CURSOR_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    Ok(BriefingCursor::from_encoded(encoded))
}

fn decode_page_cursor(cursor: &BriefingCursor) -> Result<BriefingCursorClaims, StoreError> {
    if cursor.as_encoded().len() > MAX_BRIEFING_CURSOR_BYTES {
        return Err(StoreError::InvalidBriefingCursor);
    }
    serde_json::from_str(cursor.as_encoded()).map_err(|_| StoreError::InvalidBriefingCursor)
}

fn to_i64(cursor: EventCursor) -> Result<i64, StoreError> {
    i64::try_from(cursor.get()).map_err(|_| StoreError::MalformedRecord)
}

fn parse_task(value: &str) -> Result<TaskId, StoreError> {
    serde_json::from_str(&format!("\"{value}\"")).map_err(|_| StoreError::MalformedRecord)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, ProjectId, QueueItemId, Scope};

    #[test]
    fn page_filters_projects_and_keeps_open_interval_high_water_fixed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("briefing.sqlite3");
        let store = Store::open(&path).unwrap();
        let first_project = ProjectId::new();
        let second_project = ProjectId::new();
        store
            .create_project(CommandId::new(), first_project, "first")
            .unwrap();
        store
            .create_project(CommandId::new(), second_project, "second")
            .unwrap();

        let interval = hull_core::AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: hull_core::AwayPolicyRevision::FIRST,
                mode: hull_core::PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();

        let task = TaskId::new();
        let item = QueueItemId::new();
        for _ in 0..2 {
            append_completed(&store, first_project, task, item);
        }
        append_completed(&store, second_project, TaskId::new(), QueueItemId::new());

        let first = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![first_project],
                cursor: None,
                limit: 1,
            })
            .unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].project, first_project);
        let continuation = first
            .next
            .clone()
            .expect("second authorized completion remains");
        let pinned = first.high_water;

        append_completed(&store, first_project, TaskId::new(), QueueItemId::new());
        let second = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![first_project],
                cursor: Some(continuation),
                limit: 1,
            })
            .unwrap();
        assert_eq!(second.high_water, pinned);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].project, first_project);
        assert!(second.next.is_none());
    }

    fn append_completed(store: &Store, project: ProjectId, task: TaskId, item: QueueItemId) {
        store
            .with_connection(|connection| {
                let transaction = connection.transaction()?;
                let scope = Scope::new(project, None, None).unwrap();
                crate::append_event(
                    &transaction,
                    &scope,
                    hull_core::AggregateId::QueueItem(item),
                    1,
                    CommandId::new(),
                    Actor::System,
                    DomainEvent::QueueItemClosed {
                        task,
                        item,
                        reason: QueueItemCloseReason::Completed,
                        successor: None,
                    },
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
    }
}
