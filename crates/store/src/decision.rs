use hull_core::{
    Actor, AttemptId, DecisionAnswer, DecisionBlockerPin, DecisionId, DecisionRequest,
    DecisionRevision, DecisionSnapshot, DecisionState, DecisionUrgency, DomainEvent, EventCursor,
    EventEnvelope, Generation, ModelProposalPin, ModelProposalReplayKey, ModelProposalRevision,
    ModelProposalStatus, OwnerFence, ProjectId, QueueItemId, RunId, RunStopReason, SeatId, TaskId,
    Timestamp, UserModelProposal, WakeId,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{CommitReceipt, StoreError};

const MAX_PROJECT_CONTEXT: usize = 100;
const MAX_DECISION_PAGE: usize = 100;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionInput {
    pub command_id: hull_core::CommandId,
    pub actor: Actor,
    pub fence: OwnerFence,
    pub request: DecisionRequest,
}

/// Atomically interrupts a run and creates its user-facing stuck decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StopRunWithDecisionInput {
    pub command_id: hull_core::CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub reason: RunStopReason,
    pub fence: OwnerFence,
    pub decision: DecisionRequest,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdvanceDecisionRouteInput {
    pub command_id: hull_core::CommandId,
    pub decision: DecisionId,
    pub expected_revision: DecisionRevision,
    pub actor: Actor,
    pub fence: Option<OwnerFence>,
    pub user_override_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerDecisionInput {
    pub answer: DecisionAnswer,
    pub fence: Option<OwnerFence>,
    pub continuation_wake: Option<WakeId>,
}

/// Receipt-first persistence of one explicitly requested model suggestion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordDecisionModelProposalInput {
    pub command_id: hull_core::CommandId,
    pub actor: Actor,
    pub replay_key: ModelProposalReplayKey,
    pub proposal: UserModelProposal,
}

/// Explicit human rejection or time-based expiry of the current proposal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TransitionDecisionModelProposalInput {
    pub command_id: hull_core::CommandId,
    pub actor: Actor,
    pub decision: DecisionId,
    pub expected_request_revision: hull_core::DecisionRevision,
    pub expected_proposal: ModelProposalPin,
    pub at: Timestamp,
    pub transition: ProposalTerminalTransition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalTerminalTransition {
    Reject,
    Expire,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionModelProposalReceipt {
    pub receipt: CommitReceipt,
    pub proposal: UserModelProposal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CancelDecisionInput {
    pub command_id: hull_core::CommandId,
    pub decision: DecisionId,
    pub expected_revision: DecisionRevision,
    pub actor: Actor,
    pub fence: Option<OwnerFence>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub snapshot: DecisionSnapshot,
    pub created_cursor: EventCursor,
    pub updated_cursor: EventCursor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionInboxFilter {
    WaitingOnYou,
    InProgressElsewhere,
    Answered,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionInboxAfter {
    pub urgency: DecisionUrgency,
    pub created_at: Timestamp,
    pub decision: DecisionId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionInboxCursor {
    pub actor: Actor,
    pub authorized_projects: Vec<ProjectId>,
    pub filter: DecisionInboxFilter,
    pub high_water: EventCursor,
    pub after: Option<DecisionInboxAfter>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionInboxPage {
    pub decisions: Vec<DecisionSnapshot>,
    pub high_water: EventCursor,
    pub next: Option<DecisionInboxCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionHistoryCursor {
    pub actor: Actor,
    pub authorized_projects: Vec<ProjectId>,
    pub project: ProjectId,
    pub decision: DecisionId,
    pub high_water: EventCursor,
    pub after: Option<EventCursor>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionHistoryPage {
    pub events: Vec<EventEnvelope>,
    pub high_water: EventCursor,
    pub next: Option<DecisionHistoryCursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionNotificationKind {
    Requested,
    Routed,
    Answered,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionNotificationEligibility {
    Current,
    Superseded,
    HeldByHumanControl,
}

/// Safe outbox projection, deliberately excluding decision and artifact content.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionNotification {
    pub event: hull_core::EventId,
    pub cursor: EventCursor,
    pub project: ProjectId,
    pub decision: DecisionId,
    pub revision: DecisionRevision,
    pub kind: DecisionNotificationKind,
    pub recipient: Actor,
    pub urgency: DecisionUrgency,
    pub eligibility: DecisionNotificationEligibility,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutboxPage {
    pub notifications: Vec<DecisionNotification>,
    pub high_water: EventCursor,
    pub next: Option<DecisionOutboxCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutboxCursor {
    pub actor: Actor,
    pub authorized_projects: Vec<ProjectId>,
    pub high_water: EventCursor,
    pub after: Option<EventCursor>,
}
mod commands;
mod queries;

fn canonical_projects(projects: &[ProjectId]) -> Result<Vec<ProjectId>, StoreError> {
    if projects.is_empty() || projects.len() > MAX_PROJECT_CONTEXT {
        return Err(StoreError::LimitExceeded);
    }
    let mut canonical = projects.to_vec();
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn validate_read_context(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
) -> Result<(), StoreError> {
    for project in projects {
        crate::validate_project_exists(transaction, *project)?;
    }
    Ok(())
}

fn validate_snapshot_scope(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
) -> Result<(), StoreError> {
    crate::validate_scope_parents(transaction, &snapshot.request.scope)
}

fn validate_linked_work(
    transaction: &Transaction<'_>,
    request: &DecisionRequest,
    task: TaskId,
    item: QueueItemId,
) -> Result<(), StoreError> {
    let scope = crate::work_scope(transaction, task)?;
    if scope != request.scope {
        return Err(StoreError::InvalidDecision);
    }
    let linked: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id=?1 AND task_id=?2)",
        params![item.to_string(), task.to_string()],
        |row| row.get(0),
    )?;
    if linked {
        Ok(())
    } else {
        Err(StoreError::WorkObligationNotFound)
    }
}

fn load_blocker_pin(
    transaction: &Transaction<'_>,
    request: &DecisionRequest,
    task: TaskId,
    item: QueueItemId,
) -> Result<DecisionBlockerPin, StoreError> {
    validate_linked_work(transaction, request, task, item)?;
    let row: Option<(String, String, Option<String>, i64)> = transaction
        .query_row(
            "SELECT q.owner,q.state,q.blocked_reason,q.version FROM queue_items q WHERE q.id=?1 AND q.task_id=?2",
            params![item.to_string(), task.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
        )
        .optional()?;
    let Some((owner_text, state, reason, version)) = row else {
        return Err(StoreError::WorkObligationNotFound);
    };
    if state != "pending"
        || reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty())
    {
        return Err(StoreError::WorkBlocked);
    }
    let owner = crate::parse_id::<SeatId>(&owner_text)?;
    let owner_generation: Option<i64> = transaction
        .query_row(
            "SELECT generation FROM owner_leases WHERE seat_id=?1",
            [owner.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let control_revision: Option<i64> = transaction
        .query_row(
            "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
            params![request.scope.project().to_string(), owner.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(DecisionBlockerPin {
        task,
        item,
        queue_version: u64::try_from(version)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        owner,
        owner_generation: owner_generation
            .map(|generation| {
                u64::try_from(generation)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .transpose()?
            .map(Generation::new)
            .transpose()
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        control_revision: control_revision
            .map(|revision| {
                u64::try_from(revision)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .transpose()?,
    })
}

fn save_snapshot(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    cursor: EventCursor,
) -> Result<(), StoreError> {
    let request = &snapshot.request;
    let urgency = match request.urgency {
        DecisionUrgency::Urgent => "urgent",
        DecisionUrgency::Normal => "normal",
    };
    let state = match request.state {
        DecisionState::Open => "open",
        DecisionState::Answered => "answered",
        DecisionState::Cancelled => "cancelled",
    };
    let holder = request
        .current_holder()
        .map(|actor| serde_json::to_string(&actor))
        .transpose()?
        .unwrap_or_else(|| "null".to_owned());
    transaction.execute(
        "INSERT INTO decision_snapshots(project_id,decision_id,cursor,urgency,created_at,current_holder_json,state,snapshot_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            request.scope.project().to_string(),
            request.id.to_string(),
            i64::try_from(cursor.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            urgency,
            request.created_at.as_utc().to_rfc3339(),
            holder,
            state,
            serde_json::to_string(snapshot)?,
        ],
    )?;
    Ok(())
}

fn load_decision_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    decision: DecisionId,
) -> Result<DecisionRecord, StoreError> {
    let row: Option<(String, i64, i64)> = transaction
        .query_row(
            "SELECT snapshot_json,
                    (SELECT MIN(cursor) FROM decision_snapshots WHERE project_id=?1 AND decision_id=?2),
                    cursor
             FROM decision_snapshots WHERE project_id=?1 AND decision_id=?2
             ORDER BY cursor DESC LIMIT 1",
            params![project.to_string(), decision.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        )
        .optional()?;
    let Some((json, created, updated)) = row else {
        return Err(StoreError::DecisionNotFound);
    };
    Ok(DecisionRecord {
        snapshot: serde_json::from_str(&json)?,
        created_cursor: EventCursor::new(
            u64::try_from(created)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ),
        updated_cursor: EventCursor::new(
            u64::try_from(updated)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ),
    })
}

fn latest_decision(
    transaction: &Transaction<'_>,
    decision: DecisionId,
) -> Result<DecisionSnapshot, StoreError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT project_id,snapshot_json FROM decision_snapshots WHERE decision_id=?1 ORDER BY cursor DESC LIMIT 1",
            [decision.to_string()],
            |row| Ok((row.get(0)?,row.get(1)?)),
        )
        .optional()?;
    let Some((_project, json)) = row else {
        return Err(StoreError::DecisionNotFound);
    };
    Ok(serde_json::from_str(&json)?)
}

fn resolve_read_proposal_status(
    transaction: &Transaction<'_>,
    snapshot: &mut DecisionSnapshot,
) -> Result<(), StoreError> {
    let Some(proposal) = snapshot.model_proposal.as_mut() else {
        return Ok(());
    };
    if proposal.status != ModelProposalStatus::Proposed {
        return Ok(());
    }
    if proposal.expires_at <= Timestamp::now() {
        proposal.status = ModelProposalStatus::Expired {
            at: proposal.expires_at,
        };
        return Ok(());
    }
    let decision_is_current = snapshot.request.state == DecisionState::Open
        && proposal.decision == snapshot.request.id
        && proposal.request_revision == snapshot.request.revision;
    let model_is_current = match crate::user_model::validate_proposal_pins(transaction, proposal) {
        Ok(()) => true,
        Err(
            StoreError::RevisionConflict
            | StoreError::ControlBlocked
            | StoreError::UserModelNotFound
            | StoreError::UserModelScopeConflict,
        ) => false,
        Err(error) => return Err(error),
    };
    if !decision_is_current || !model_is_current {
        proposal.status = ModelProposalStatus::Invalidated {
            reason: "A decision or user model input has changed".to_owned(),
            at: Timestamp::now(),
        };
    }
    Ok(())
}

fn proposal_from_receipt(
    transaction: &Transaction<'_>,
    command_id: hull_core::CommandId,
    replay_key: &ModelProposalReplayKey,
) -> Result<Option<UserModelProposal>, StoreError> {
    let receipt_json: Option<String> = transaction
        .query_row(
            "SELECT receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(receipt_json) = receipt_json else {
        return Ok(None);
    };
    let receipt: CommitReceipt = serde_json::from_str(&receipt_json)?;
    let proposal = proposal_at_receipt(transaction, &receipt)?;
    let cursor = receipt.first_cursor.ok_or(StoreError::MalformedRecord)?;
    let payload: String = transaction.query_row(
        "SELECT payload FROM events WHERE cursor=?1",
        [i64::try_from(cursor.get())
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?],
        |row| row.get(0),
    )?;
    let envelope: EventEnvelope = serde_json::from_str(&payload)?;
    if envelope.correlation != command_id
        || !matches!(
            envelope.event,
            DomainEvent::DecisionModelProposalRecorded {
                replay_key: stored_key,
                ..
            } if stored_key == *replay_key
        )
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    Ok(Some(proposal))
}

fn proposal_at_receipt(
    transaction: &Transaction<'_>,
    receipt: &CommitReceipt,
) -> Result<UserModelProposal, StoreError> {
    let cursor = receipt.first_cursor.ok_or(StoreError::MalformedRecord)?;
    let payload: String = transaction.query_row(
        "SELECT payload FROM events WHERE cursor=?1",
        [i64::try_from(cursor.get())
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?],
        |row| row.get(0),
    )?;
    let envelope: EventEnvelope = serde_json::from_str(&payload)?;
    match envelope.event {
        DomainEvent::DecisionModelProposalRecorded { proposal, .. }
        | DomainEvent::DecisionModelProposalRejected { proposal, .. }
        | DomainEvent::DecisionModelProposalExpired { proposal, .. } => Ok(proposal),
        DomainEvent::DecisionAnswered { snapshot, answer } if answer.model_proposal.is_some() => {
            snapshot.model_proposal.ok_or(StoreError::MalformedRecord)
        }
        _ => Err(StoreError::CommandPayloadConflict),
    }
}

fn replay_key_matches_proposal(key: &ModelProposalReplayKey, proposal: &UserModelProposal) -> bool {
    key.proposal_id == proposal.id
        && key.generation_command == proposal.generation_command
        && key.decision == proposal.decision
        && key.request_revision == proposal.request_revision
        && key.expected_proposal.map(|pin| pin.id) == proposal.supersedes
        && key.model == proposal.model
        && key.scope == proposal.scope
        && key.model_state == proposal.model_state
        && key.model_revision == proposal.model_revision
        && key.evidence_cursor == proposal.evidence_cursor
        && key.source_set_revision == proposal.source_set_revision
        && key.sources == proposal.sources
        && key.evidence == proposal.evidence
        && key.generation_run == proposal.generation_run
        && key.generation_attempt == proposal.generation_attempt
        && key.route == proposal.route
        && key.route_source == proposal.route_source
        && key.created_at == proposal.created_at
        && key.expires_at == proposal.expires_at
}

fn next_proposal_revision(
    revision: ModelProposalRevision,
) -> Result<ModelProposalRevision, StoreError> {
    revision
        .get()
        .checked_add(1)
        .and_then(|next| ModelProposalRevision::new(next).ok())
        .ok_or(StoreError::LimitExceeded)
}

fn validate_pinned_blocker(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
) -> Result<(), StoreError> {
    let pin = snapshot
        .blocker_pin
        .ok_or(StoreError::DecisionBlockerChanged)?;
    let current: Option<(String, String, Option<String>, i64)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason,version FROM queue_items WHERE id=?1 AND task_id=?2",
            params![pin.item.to_string(), pin.task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((owner, state, reason, version)) = current else {
        return Err(StoreError::DecisionBlockerChanged);
    };
    if owner != pin.owner.to_string()
        || state != "pending"
        || reason.is_none()
        || u64::try_from(version).ok() != Some(pin.queue_version)
    {
        return Err(StoreError::DecisionBlockerChanged);
    }
    let owner_generation: Option<i64> = transaction
        .query_row(
            "SELECT generation FROM owner_leases WHERE seat_id=?1",
            [pin.owner.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let owner_generation = owner_generation
        .map(|value| {
            u64::try_from(value)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
        .transpose()?;
    if owner_generation != pin.owner_generation.map(Generation::get) {
        return Err(StoreError::DecisionBlockerChanged);
    }
    let control_revision: Option<i64> = transaction
        .query_row(
            "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
            params![
                snapshot.request.scope.project().to_string(),
                pin.owner.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let control_revision = control_revision
        .map(|value| {
            u64::try_from(value)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
        .transpose()?;
    if control_revision != pin.control_revision {
        return Err(StoreError::DecisionBlockerChanged);
    }
    Ok(())
}

fn authorize_cancel(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    actor: Actor,
    fence: Option<OwnerFence>,
) -> Result<(), StoreError> {
    match actor {
        Actor::User => {
            if fence.is_none() {
                Ok(())
            } else {
                Err(StoreError::DecisionNotAuthorized)
            }
        }
        Actor::System => Err(StoreError::DecisionNotAuthorized),
        Actor::Seat(seat) => {
            let supplied = fence.ok_or(StoreError::DecisionNotAuthorized)?;
            if supplied.seat != seat {
                return Err(StoreError::DecisionNotAuthorized);
            }
            let is_requester = seat == snapshot.request.origin.requester
                && supplied.generation == snapshot.request.origin.requester_generation;
            let is_holder = snapshot.request.current_holder() == Some(actor);
            if !is_requester && !is_holder {
                return Err(StoreError::DecisionNotAuthorized);
            }
            crate::validate_fence(transaction, supplied)
        }
    }
}

fn validate_page_limit(limit: usize) -> Result<(), StoreError> {
    if limit == 0 || limit > MAX_DECISION_PAGE {
        Err(StoreError::LimitExceeded)
    } else {
        Ok(())
    }
}

fn validate_context_cursor(
    transaction: &Transaction<'_>,
    _actor: Actor,
    _projects: &[ProjectId],
    high_water: EventCursor,
    context_matches: bool,
) -> Result<(), StoreError> {
    if !context_matches {
        return Err(StoreError::InvalidDecisionCursor);
    }
    validate_high_water(transaction, high_water)
}

fn validate_high_water(
    transaction: &Transaction<'_>,
    high_water: EventCursor,
) -> Result<(), StoreError> {
    let current = crate::current_cursor(transaction)?;
    if high_water > current {
        return Err(StoreError::InvalidDecisionCursor);
    }
    if high_water != EventCursor::ZERO {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE cursor=?1)",
            [i64::try_from(high_water.get())
                .map_err(|source| StoreError::caused(StoreError::InvalidDecisionCursor, source))?],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::InvalidDecisionCursor);
        }
    }
    Ok(())
}

fn validate_inbox_after(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
    actor: Actor,
    filter: DecisionInboxFilter,
    high_water: EventCursor,
    after: &DecisionInboxAfter,
) -> Result<(), StoreError> {
    for project in projects {
        let snapshot_json: Option<String> = transaction
            .query_row(
                "SELECT snapshot_json FROM decision_snapshots
                 WHERE project_id=?1 AND decision_id=?2 AND cursor<=?3
                 ORDER BY cursor DESC LIMIT 1",
                params![
                    project.to_string(),
                    after.decision.to_string(),
                    i64::try_from(high_water.get()).map_err(|source| StoreError::caused(
                        StoreError::InvalidDecisionCursor,
                        source
                    ))?,
                ],
                |row| row.get(0),
            )
            .optional()?;
        let Some(snapshot_json) = snapshot_json else {
            continue;
        };
        let snapshot: DecisionSnapshot = serde_json::from_str(&snapshot_json)?;
        let request = &snapshot.request;
        let visible = match filter {
            DecisionInboxFilter::WaitingOnYou => {
                request.state == DecisionState::Open && request.current_holder() == Some(actor)
            }
            DecisionInboxFilter::InProgressElsewhere => {
                request.state == DecisionState::Open
                    && request
                        .current_holder()
                        .is_some_and(|holder| holder != actor)
            }
            DecisionInboxFilter::Answered => request.state == DecisionState::Answered,
        };
        if visible && request.created_at == after.created_at && request.urgency == after.urgency {
            return Ok(());
        }
    }
    Err(StoreError::InvalidDecisionCursor)
}

fn validate_history_after(
    transaction: &Transaction<'_>,
    project: ProjectId,
    decision: DecisionId,
    high_water: EventCursor,
    after: EventCursor,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE project_id=?1 AND cursor=?2 AND cursor<=?3
          AND json_extract(payload,'$.aggregate.kind')='decision'
          AND json_extract(payload,'$.aggregate.id')=?4)",
        params![
            project.to_string(),
            i64::try_from(after.get())
                .map_err(|source| StoreError::caused(StoreError::InvalidDecisionCursor, source))?,
            i64::try_from(high_water.get())
                .map_err(|source| StoreError::caused(StoreError::InvalidDecisionCursor, source))?,
            decision.to_string()
        ],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::InvalidDecisionCursor)
    }
}

fn validate_event_after(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
    high_water: EventCursor,
    after: EventCursor,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE cursor=?1 AND cursor<=?2
          AND json_extract(payload,'$.aggregate.kind')='decision' AND project_id IN (
            SELECT value FROM json_each(?3)))",
        params![
            i64::try_from(after.get())
                .map_err(|source| StoreError::caused(StoreError::InvalidDecisionCursor, source))?,
            i64::try_from(high_water.get())
                .map_err(|source| StoreError::caused(StoreError::InvalidDecisionCursor, source))?,
            serde_json::to_string(projects)?,
        ],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::InvalidDecisionCursor)
    }
}

fn load_inbox_project(
    transaction: &Transaction<'_>,
    project: ProjectId,
    actor: Actor,
    filter: DecisionInboxFilter,
    high_water: EventCursor,
    after: Option<&DecisionInboxAfter>,
    limit: usize,
) -> Result<Vec<DecisionSnapshot>, StoreError> {
    let actor_json = serde_json::to_string(&actor)?;
    let (state, holder) = match filter {
        DecisionInboxFilter::WaitingOnYou => ("open", Some((actor_json.as_str(), true))),
        DecisionInboxFilter::InProgressElsewhere => ("open", Some((actor_json.as_str(), false))),
        DecisionInboxFilter::Answered => ("answered", None),
    };
    let (after_rank, after_created, after_id) = after.map_or((None, None, None), |after| {
        (
            Some(urgency_rank(after.urgency)),
            Some(after.created_at.as_utc().to_rfc3339()),
            Some(after.decision.to_string()),
        )
    });
    let query_limit = i64::try_from(limit)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT snapshot_json FROM decision_snapshots d
         WHERE d.project_id=?1 AND d.cursor=(
             SELECT MAX(d2.cursor) FROM decision_snapshots d2
             WHERE d2.project_id=d.project_id AND d2.decision_id=d.decision_id AND d2.cursor<=?2
         ) AND d.state=?3
           AND (?4 IS NULL OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)>?4
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=?4 AND d.created_at>?5)
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=?4 AND d.created_at=?5 AND d.decision_id>?6)))
           AND (?7 IS NULL OR (?8=1 AND d.current_holder_json=?7) OR (?8=0 AND d.current_holder_json!=?7))
         ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id LIMIT ?9",
    )?;
    let holder_json = holder.map(|(value, _)| value);
    let holder_equal = holder.map_or(0, |(_, equal)| i64::from(equal));
    let rows = statement.query_map(
        params![
            project.to_string(),
            i64::try_from(high_water.get())
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            state,
            after_rank,
            after_created,
            after_id,
            holder_json,
            holder_equal,
            query_limit,
        ],
        |row| row.get::<_, String>(0),
    )?;
    rows.map(|row| serde_json::from_str(&row?).map_err(StoreError::from))
        .collect()
}

fn urgency_rank(urgency: DecisionUrgency) -> i64 {
    match urgency {
        DecisionUrgency::Urgent => 0,
        DecisionUrgency::Normal => 1,
    }
}

fn inbox_order(left: &DecisionSnapshot, right: &DecisionSnapshot) -> std::cmp::Ordering {
    urgency_rank(left.request.urgency)
        .cmp(&urgency_rank(right.request.urgency))
        .then_with(|| left.request.created_at.cmp(&right.request.created_at))
        .then_with(|| left.request.id.cmp(&right.request.id))
}

fn notification_for_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
) -> Result<Option<DecisionNotification>, StoreError> {
    let (snapshot, kind, recipient) = match &event.event {
        DomainEvent::DecisionCreated { snapshot } => (
            snapshot.clone(),
            DecisionNotificationKind::Requested,
            snapshot.request.current_holder(),
        ),
        DomainEvent::DecisionRouteAdvanced { snapshot, to, .. } => (
            snapshot.clone(),
            DecisionNotificationKind::Routed,
            Some(*to),
        ),
        DomainEvent::DecisionAnswered { snapshot, .. } => (
            (**snapshot).clone(),
            DecisionNotificationKind::Answered,
            Some(Actor::Seat(snapshot.request.origin.requester)),
        ),
        DomainEvent::DecisionCancelled { snapshot, .. } => (
            snapshot.clone(),
            DecisionNotificationKind::Cancelled,
            Some(Actor::Seat(snapshot.request.origin.requester)),
        ),
        _ => return Ok(None),
    };
    let Some(recipient) = recipient else {
        return Ok(None);
    };
    let project = event.scope.project().ok_or(StoreError::MalformedRecord)?;
    let latest = load_decision_record(transaction, project, snapshot.request.id)?;
    let is_current_event = latest.updated_cursor == event.cursor;
    let eligibility = if !is_current_event {
        DecisionNotificationEligibility::Superseded
    } else if let Actor::Seat(seat) = recipient {
        let expires_at: Option<String> = transaction
            .query_row(
                "SELECT expires_at FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if expires_at
            .as_deref()
            .is_some_and(|expiry| crate::is_unexpired(expiry, chrono::Utc::now()))
        {
            DecisionNotificationEligibility::HeldByHumanControl
        } else {
            DecisionNotificationEligibility::Current
        }
    } else {
        DecisionNotificationEligibility::Current
    };
    Ok(Some(DecisionNotification {
        event: event.id,
        cursor: event.cursor,
        project,
        decision: snapshot.request.id,
        revision: snapshot.request.revision,
        kind,
        recipient,
        urgency: snapshot.request.urgency,
        eligibility,
    }))
}
