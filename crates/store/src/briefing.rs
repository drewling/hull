use hull_core::{
    Actor, ArtifactRef, BriefingCursor, BriefingItem, BriefingKind, BriefingPage,
    BriefingPageInput, DecisionId, DecisionState, DomainEvent, EventCursor, EventEnvelope,
    JournalScope, QueueItemCloseReason, RunId, RunState, TaskId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::BTreeMap;

use crate::away::load_presence;
use crate::{Store, StoreError, current_cursor};

const BRIEFING_CURSOR_SCHEMA: u32 = 1;
const MAX_AUTHORIZED_PROJECTS: usize = 128;
const MAX_BRIEFING_PAGE_LIMIT: usize = 100;
const MAX_BRIEFING_EVIDENCE: usize = 32;
const MAX_BRIEFING_CURSOR_BYTES: usize = 16 * 1024;
const MAX_BRIEFING_SCAN_EVENTS: usize = 10_000;
const MAX_EVENT_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_BRIEFING_SCAN_BYTES: usize = 32 * 1024 * 1024;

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
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    pub fn briefing_page(&self, input: BriefingPageInput) -> Result<BriefingPage, StoreError> {
        if input.actor != Actor::User {
            return Err(StoreError::BriefingNotAuthorized);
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
                        || claims.last_cursor > claims.high_water
                        || claims.high_water > committed || claims.high_water < start
                        || interval
                            .ended
                            .as_ref()
                            .is_some_and(|end| claims.high_water > end.end_cursor)
                    {
                        return Err(StoreError::InvalidBriefingCursor);
                    }
                    (claims.last_cursor, claims.high_water)
                }
                None => (EventCursor::ZERO, high_water),
            };

            let mut events = Vec::new();
            let mut scanned_bytes = 0usize;
            for project in &projects {
                let remaining = MAX_BRIEFING_SCAN_EVENTS
                    .checked_sub(events.len())
                    .ok_or(StoreError::LimitExceeded)?;
                let mut statement = transaction.prepare(
                    "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?5 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor ASC LIMIT ?4",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        to_i64(EventCursor::ZERO)?,
                        to_i64(high_water)?,
                        i64::try_from(remaining + 1).map_err(|_| StoreError::LimitExceeded)?,
                        i64::try_from(MAX_EVENT_PAYLOAD_BYTES)
                            .map_err(|_| StoreError::LimitExceeded)?,
                    ],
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
                    let payload_bytes = usize::try_from(payload_bytes)
                        .map_err(|_| StoreError::LimitExceeded)?;
                    scanned_bytes = scanned_bytes
                        .checked_add(payload_bytes)
                        .ok_or(StoreError::LimitExceeded)?;
                    if events.len() == MAX_BRIEFING_SCAN_EVENTS
                        || payload_bytes > MAX_EVENT_PAYLOAD_BYTES
                        || scanned_bytes > MAX_BRIEFING_SCAN_BYTES
                    {
                        return Err(StoreError::LimitExceeded);
                    }
                    let payload = payload.ok_or(StoreError::LimitExceeded)?;
                    let envelope: EventEnvelope = serde_json::from_str(&payload)
                        .map_err(|_| StoreError::MalformedRecord)?;
                    if u64::try_from(stored_cursor).map_err(|_| StoreError::MalformedRecord)?
                        != envelope.cursor.get()
                        || envelope.scope.project() != Some(*project)
                        || envelope.project() != Some(*project)
                    {
                        return Err(StoreError::MalformedRecord);
                    }
                    events.push(envelope);
                }
            }
            events.sort_by_key(|envelope| envelope.cursor);

            let candidates = project_events(&transaction, events)?;
            let mut candidates: Vec<_> = candidates.into_iter()
                .filter(|candidate| {
                    (candidate.kind == BriefingKind::Waiting
                        || candidate.envelope.cursor > start)
                        && candidate.envelope.cursor > after
                        && candidate.envelope.cursor <= high_water
                })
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
                            decision_evidence(transaction, project, request.id, &request.evidence)?,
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

fn load_work_evidence(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
    item: hull_core::QueueItemId,
    completion_cursor: EventCursor,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT CASE WHEN length(CAST(e.artifact_json AS BLOB))<=?6 THEN e.artifact_json END FROM work_evidence e JOIN tasks t ON t.id=e.task_id JOIN queue_items q ON q.id=e.item_id AND q.task_id=e.task_id WHERE e.task_id=?1 AND e.item_id=?2 AND t.project_id=?3 AND e.event_cursor IS NOT NULL AND e.event_cursor<=?4 ORDER BY e.artifact_json LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![
            task.to_string(),
            item.to_string(),
            project.to_string(),
            to_i64(completion_cursor)?,
            i64::try_from(MAX_BRIEFING_EVIDENCE + 1).map_err(|_| StoreError::LimitExceeded)?,
            i64::try_from(MAX_EVENT_PAYLOAD_BYTES).map_err(|_| StoreError::LimitExceeded)?,
        ],
        |row| row.get::<_, Option<String>>(0),
    )?;
    let mut evidence = Vec::new();
    for row in rows {
        if evidence.len() == MAX_BRIEFING_EVIDENCE {
            return Err(StoreError::LimitExceeded);
        }
        let encoded = row?.ok_or(StoreError::LimitExceeded)?;
        if encoded.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(StoreError::LimitExceeded);
        }
        evidence.push(serde_json::from_str(&encoded).map_err(|_| StoreError::MalformedRecord)?);
    }
    Ok(evidence)
}

fn decision_evidence(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    decision: DecisionId,
    pinned: &[ArtifactRef],
) -> Result<Vec<ArtifactRef>, StoreError> {
    if pinned.len() > MAX_BRIEFING_EVIDENCE {
        return Err(StoreError::LimitExceeded);
    }
    let current: Option<Option<String>> = transaction
        .query_row(
            "SELECT CASE WHEN length(CAST(snapshot_json AS BLOB))<=?3 THEN snapshot_json END FROM decision_snapshots WHERE project_id=?1 AND decision_id=?2 ORDER BY cursor DESC LIMIT 1",
            params![
                project.to_string(),
                decision.to_string(),
                i64::try_from(MAX_EVENT_PAYLOAD_BYTES).map_err(|_| StoreError::LimitExceeded)?,
            ],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(Vec::new());
    };
    let current = current.ok_or(StoreError::LimitExceeded)?;
    let snapshot: hull_core::DecisionSnapshot =
        serde_json::from_str(&current).map_err(|_| StoreError::MalformedRecord)?;
    if snapshot.request.scope.project() != project || snapshot.request.id != decision {
        return Err(StoreError::MalformedRecord);
    }
    Ok(pinned
        .iter()
        .filter(|artifact| snapshot.request.evidence.contains(artifact))
        .cloned()
        .collect())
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
    use hull_core::{
        AwayIntervalId, AwayPolicyRevision, CommandId, ContentHash, OwnerFence, PresenceMode,
        ProjectId, ProjectRelativePath, QueueItemCloseReason, QueueItemId, Scope, SeatId,
        Timestamp,
    };

    #[test]
    fn public_store_cursor_survives_return_and_reopen_without_widening() {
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

        let owner = SeatId::new();
        let fence = store
            .acquire_owner(
                owner,
                "briefing-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let first = create_work(&store, first_project, owner);
        let second = create_work(&store, first_project, owner);
        let irrelevant = create_work(&store, second_project, owner);

        let interval = AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: hull_core::AwayPolicyRevision::FIRST,
                mode: hull_core::PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();

        complete_work(&store, first.0, first.1, owner, fence);
        complete_work(&store, second.0, second.1, owner, fence);
        complete_work(&store, irrelevant.0, irrelevant.1, owner, fence);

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

        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Present,
                interval: Some(interval),
            })
            .unwrap();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(3).unwrap(),
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })
            .unwrap();
        let later = create_work(&store, first_project, owner);
        complete_work(&store, later.0, later.1, owner, fence);
        drop(store);
        let store = Store::open(&path).unwrap();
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

    #[test]
    fn public_store_briefing_pages_one_hundred_items_and_rejects_limit_101() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("briefing-limit.sqlite3")).unwrap();
        let project = ProjectId::new();
        let owner = SeatId::new();
        store
            .create_project(CommandId::new(), project, "briefing limit")
            .unwrap();
        let fence = store
            .acquire_owner(
                owner,
                "briefing-limit-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let interval = AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();

        for _ in 0..101 {
            let (task, item) = create_work(&store, project, owner);
            complete_work(&store, task, item, owner, fence);
        }

        let first = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 100,
            })
            .unwrap();
        assert_eq!(first.items.len(), 100);
        assert!(first.next.is_some());
        assert!(
            first
                .items
                .iter()
                .all(|item| item.kind == BriefingKind::WorkCompleted)
        );

        let last = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: first.next,
                limit: 100,
            })
            .unwrap();
        assert_eq!(last.items.len(), 1);
        assert!(last.next.is_none());

        assert!(matches!(
            store.briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 101,
            }),
            Err(StoreError::LimitExceeded)
        ));
    }

    #[test]
    fn briefing_includes_pre_away_evidence_linked_to_the_completed_obligation() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("evidence.sqlite3")).unwrap();
        let project = ProjectId::new();
        let owner = SeatId::new();
        store
            .create_project(CommandId::new(), project, "evidence")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, owner, "owner", "worker")
            .unwrap();
        let fence = store
            .acquire_owner(
                owner,
                "briefing-evidence-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let task = TaskId::new();
        let item = QueueItemId::new();
        store
            .create_work(crate::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "evidence task".to_owned(),
                outcome: "completed".to_owned(),
                done_condition: "verified".to_owned(),
                first_obligation: item,
                owner,
                source_revision: None,
            })
            .unwrap();
        let evidence = ArtifactRef {
            path: ProjectRelativePath::new("proof/result.txt").unwrap(),
            content_hash: ContentHash::sha256(b"verified result"),
            media_type: Some("text/plain".to_owned()),
        };
        store
            .attach_work_evidence(CommandId::new(), task, item, 1, fence, evidence.clone())
            .unwrap();

        let interval = AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();
        store
            .close_queue_item(
                CommandId::new(),
                task,
                item,
                owner,
                QueueItemCloseReason::Completed,
                fence,
            )
            .unwrap();

        let page = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 10,
            })
            .unwrap();
        let completed = page
            .items
            .iter()
            .find(|entry| entry.kind == BriefingKind::WorkCompleted)
            .unwrap();
        assert_eq!(completed.task, Some(task));
        assert_eq!(completed.evidence, vec![evidence]);
    }

    #[test]
    fn public_store_evidence_limit_returns_32_and_rejects_33() {
        let (_directory, store, project, interval, _task, expected) = evidence_briefing_fixture(32);
        let page = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 10,
            })
            .unwrap();
        let completed = page
            .items
            .iter()
            .find(|item| item.kind == BriefingKind::WorkCompleted)
            .unwrap();
        assert_eq!(completed.evidence, expected);

        let (_directory, store, project, interval, _task, _) = evidence_briefing_fixture(33);
        assert!(matches!(
            store.briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 10,
            }),
            Err(StoreError::LimitExceeded)
        ));
    }

    #[test]
    fn migration_backfills_evidence_cursor_without_changing_event_rows_or_receipts() {
        let (directory, store, _project, _interval, task, _) = evidence_briefing_fixture(1);
        let database = directory.path().join("evidence-limit.sqlite3");
        drop(store);
        let before = rusqlite::Connection::open(&database).unwrap();
        let events_before: Vec<(i64, String, String)> = {
            let mut statement = before
                .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
                .unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let sequence_before: i64 = before
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let receipts_before: i64 = before
            .query_row("SELECT COUNT(*) FROM receipts", [], |row| row.get(0))
            .unwrap();
        before
            .execute_batch(
                "ALTER TABLE work_evidence DROP COLUMN event_cursor; PRAGMA user_version=16;",
            )
            .unwrap();
        drop(before);

        let reopened = Store::open(&database).unwrap();
        drop(reopened);
        let after = rusqlite::Connection::open(&database).unwrap();
        let events_after: Vec<(i64, String, String)> = {
            let mut statement = after
                .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
                .unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let sequence_after: i64 = after
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let receipts_after: i64 = after
            .query_row("SELECT COUNT(*) FROM receipts", [], |row| row.get(0))
            .unwrap();
        let evidence_cursor: i64 = after
            .query_row(
                "SELECT event_cursor FROM work_evidence WHERE task_id=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let expected_cursor: i64 = after
            .query_row(
                "SELECT MIN(cursor) FROM events WHERE project_id=(SELECT project_id FROM tasks WHERE id=?1) AND json_extract(payload,'$.event.kind')='work_evidence_attached' AND json_extract(payload,'$.event.data.task')=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events_after, events_before);
        assert_eq!(sequence_after, sequence_before);
        assert_eq!(receipts_after, receipts_before);
        assert_eq!(evidence_cursor, expected_cursor);
    }

    #[test]
    fn briefing_includes_pre_interval_waiting_from_its_source_event() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("waiting.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "waiting")
            .unwrap();
        let owner = SeatId::new();
        let fence = store
            .acquire_owner(
                owner,
                "briefing-waiting-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let task = TaskId::new();
        let item = QueueItemId::new();
        store
            .create_task(CommandId::new(), project, task, "blocked task", item, owner)
            .unwrap();
        let blocked = store
            .set_obligation_blocked(
                CommandId::new(),
                task,
                item,
                1,
                fence,
                Some("waiting".into()),
            )
            .unwrap();
        let blocked_cursor = blocked.last_cursor.unwrap();
        let interval = AwayIntervalId::new();
        let started = store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();
        let start_cursor = started.last_cursor.unwrap();
        let page = store
            .briefing_page(BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: vec![project],
                cursor: None,
                limit: 10,
            })
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].kind, BriefingKind::Waiting);
        assert_eq!(page.items[0].task, Some(task));
        assert_eq!(page.items[0].cursor, blocked_cursor);
        assert!(page.items[0].cursor < start_cursor);
    }

    fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
        let task = TaskId::new();
        let item = hull_core::QueueItemId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "briefing task",
                item,
                owner,
            )
            .unwrap();
        (task, item)
    }

    fn complete_work(
        store: &Store,
        task: TaskId,
        item: QueueItemId,
        owner: SeatId,
        fence: OwnerFence,
    ) {
        store
            .close_queue_item(
                CommandId::new(),
                task,
                item,
                owner,
                QueueItemCloseReason::Completed,
                fence,
            )
            .unwrap();
    }

    fn evidence_briefing_fixture(
        evidence_count: usize,
    ) -> (
        tempfile::TempDir,
        Store,
        ProjectId,
        AwayIntervalId,
        TaskId,
        Vec<ArtifactRef>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("evidence-limit.sqlite3")).unwrap();
        let project = ProjectId::new();
        let owner = SeatId::new();
        store
            .create_project(CommandId::new(), project, "evidence limit")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, owner, "owner", "worker")
            .unwrap();
        let fence = store
            .acquire_owner(
                owner,
                "briefing-evidence-limit-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let task = TaskId::new();
        let item = QueueItemId::new();
        store
            .create_work(crate::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "evidence limit task".to_owned(),
                outcome: "completed".to_owned(),
                done_condition: "verified".to_owned(),
                first_obligation: item,
                owner,
                source_revision: None,
            })
            .unwrap();
        let mut evidence = Vec::new();
        for revision in 1..=evidence_count {
            let reference = ArtifactRef {
                path: ProjectRelativePath::new(format!("proof/{revision}.txt")).unwrap(),
                content_hash: ContentHash::sha256(revision.to_string().as_bytes()),
                media_type: Some("text/plain".to_owned()),
            };
            store
                .attach_work_evidence(
                    CommandId::new(),
                    task,
                    item,
                    u64::try_from(revision).unwrap(),
                    fence,
                    reference.clone(),
                )
                .unwrap();
            evidence.push(reference);
        }
        let interval = AwayIntervalId::new();
        store
            .set_presence(hull_core::SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();
        complete_work(&store, task, item, owner, fence);
        (directory, store, project, interval, task, evidence)
    }
}
