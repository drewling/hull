use hull_core::{
    Actor, AggregateId, AnswerOrigin, DecisionAnswer, DecisionBlockerPin, DecisionHopState,
    DecisionId, DecisionQuestionKind, DecisionRequest, DecisionRevision, DecisionSnapshot,
    DecisionState, DecisionUrgency, DomainEvent, EventCursor, EventEnvelope, Generation,
    ModelProposalContent, ModelProposalPin, ModelProposalReplayKey, ModelProposalRevision,
    ModelProposalStatus, ModelScope, OwnerFence, ProjectId, QueueItemId, SeatId, TaskId, Timestamp,
    UserModelProposal, WakeId,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{CommitReceipt, Store, StoreError};

const MAX_PROJECT_CONTEXT: usize = 100;
const MAX_DECISION_PAGE: usize = 100;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionInput {
    pub command_id: hull_core::CommandId,
    pub actor: Actor,
    pub fence: OwnerFence,
    pub request: DecisionRequest,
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

impl Store {
    /// Persists a validated first decision request and its immutable blocker pin.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid request state, project/work scope, actor/fence, or persistence.
    // The command input is intentionally owned at this public boundary and borrowed by its transaction.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned decision command is hashed and persisted as one immutable receipt input."
    )]
    pub fn create_decision(&self, input: CreateDecisionInput) -> Result<CommitReceipt, StoreError> {
        let hash = crate::payload_hash(
            "create_decision",
            &(input.actor, input.fence, &input.request),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let request = &input.request;
            let decision_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decision_snapshots WHERE decision_id=?1)",
                [request.id.to_string()],
                |row| row.get(0),
            )?;
            if decision_exists {
                return Err(StoreError::DecisionAlreadyExists);
            }
            if request.validate().is_err()
                || request.state != DecisionState::Open
                || request.revision != DecisionRevision::FIRST
                || request.current_hop != Some(0)
                || request.route[0].state != DecisionHopState::Current
                || request
                    .route
                    .iter()
                    .skip(1)
                    .any(|hop| hop.state != DecisionHopState::Waiting)
                || input.actor != Actor::Seat(request.origin.requester)
                || input.fence.seat != request.origin.requester
                || input.fence.generation != request.origin.requester_generation
            {
                return Err(StoreError::InvalidDecisionState);
            }
            crate::validate_scope_parents(&transaction, &request.scope)?;
            crate::validate_seat_membership(
                &transaction,
                request.scope.project(),
                request.origin.requester,
            )?;
            for hop in &request.route {
                if let Actor::Seat(seat) = hop.holder {
                    crate::validate_seat_membership(&transaction, request.scope.project(), seat)?;
                }
            }
            crate::validate_fence(&transaction, input.fence)?;
            let pin = match (
                request.question_kind,
                request.origin.task,
                request.origin.obligation,
            ) {
                (DecisionQuestionKind::ResolveBlock, Some(task), Some(item)) => {
                    Some(load_blocker_pin(&transaction, request, task, item)?)
                }
                (DecisionQuestionKind::ResolveBlock, _, _) => {
                    return Err(StoreError::InvalidDecision);
                }
                (_, Some(task), Some(item)) => {
                    validate_linked_work(&transaction, request, task, item)?;
                    None
                }
                (_, None, None) => None,
                _ => return Err(StoreError::InvalidDecision),
            };
            let snapshot = DecisionSnapshot {
                request: request.clone(),
                blocker_pin: pin,
                model_proposal: None,
            };
            let cursor = crate::append_event(
                &transaction,
                &request.scope,
                AggregateId::Decision(request.id),
                request.revision.get(),
                input.command_id,
                input.actor,
                DomainEvent::DecisionCreated {
                    snapshot: snapshot.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: request.origin.task,
                queue_item: request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads an authorized decision snapshot and its creation/update cursors.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown/out-of-scope decision or malformed persisted data.
    pub fn get_decision(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<DecisionRecord, StoreError> {
        let projects = canonical_projects(authorized_projects)?;
        if !projects.contains(&project) {
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let mut record = load_decision_record(&transaction, project, decision)?;
            validate_snapshot_scope(&transaction, &record.snapshot)?;
            resolve_read_proposal_status(&transaction, &mut record.snapshot)?;
            let _ = actor;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Returns the committed proposal for an exact generation request before Runtime calls a provider.
    ///
    /// The lookup uses the command receipt primary key and the event cursor primary key. It never
    /// scans the journal, and a reused command with different immutable inputs conflicts.
    ///
    /// # Errors
    /// Returns an error when persisted receipts or events are malformed or the database fails.
    pub fn decision_model_proposal_replay(
        &self,
        command_id: hull_core::CommandId,
        replay_key: &ModelProposalReplayKey,
    ) -> Result<Option<DecisionModelProposalReceipt>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let proposal = proposal_from_receipt(&transaction, command_id, replay_key)?;
            let result = proposal
                .map(|proposal| {
                    let json: String = transaction.query_row(
                        "SELECT receipt_json FROM receipts WHERE command_id=?1",
                        [command_id.to_string()],
                        |row| row.get(0),
                    )?;
                    Ok::<_, StoreError>(DecisionModelProposalReceipt {
                        receipt: serde_json::from_str(&json)?,
                        proposal,
                    })
                })
                .transpose()?;
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Records one explicit manual-review suggestion and its replay key atomically.
    ///
    /// # Errors
    /// Returns an error when the request is stale, the proposal pins are invalid, the command
    /// conflicts with an existing receipt, or persistence fails.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "One transaction records the model proposal, revision, event, receipt, and replay outcome from the owned command."
    )]
    pub fn record_decision_model_proposal(
        &self,
        input: RecordDecisionModelProposalInput,
    ) -> Result<DecisionModelProposalReceipt, StoreError> {
        let hash = crate::payload_hash(
            "record_decision_model_proposal",
            &(input.actor, &input.replay_key, &input.proposal),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                let proposal =
                    proposal_from_receipt(&transaction, input.command_id, &input.replay_key)?
                        .ok_or(StoreError::MalformedRecord)?;
                return Ok(DecisionModelProposalReceipt { receipt, proposal });
            }
            let proposal = &input.proposal;
            let key = &input.replay_key;
            if input.actor != Actor::User
                || input.command_id != key.proposal_command
                || proposal.generation_command != key.generation_command
                || !replay_key_matches_proposal(key, proposal)
                || proposal.status != ModelProposalStatus::Proposed
                || proposal.revision.get() != 1
                || proposal.confidence != hull_core::ModelProposalConfidence::Unevaluated
                || proposal.expires_at <= Timestamp::now()
                || proposal.expires_at <= proposal.created_at
            {
                return Err(StoreError::InvalidDecision);
            }
            let mut snapshot = latest_decision(&transaction, proposal.decision)?;
            if snapshot.request.state != DecisionState::Open
                || snapshot.request.current_holder() != Some(Actor::User)
                || snapshot.request.revision != key.request_revision
                || snapshot.request.id != key.decision
                || snapshot.request.scope.project() != key.project
                || snapshot.model_proposal.as_ref().map(UserModelProposal::pin)
                    != key.expected_proposal
            {
                return Err(StoreError::RevisionConflict);
            }
            if proposal.scope != ModelScope::OwnerGlobal
                && proposal.scope != ModelScope::Project(snapshot.request.scope.project())
            {
                return Err(StoreError::InvalidDecision);
            }
            if let ModelProposalContent::Suggested(answer) = &proposal.content {
                let candidate = hull_core::DecisionAnswer {
                    decision: snapshot.request.id,
                    expected_revision: snapshot.request.revision,
                    command: input.command_id,
                    actor: Actor::User,
                    origin: hull_core::AnswerOrigin::Manual,
                    selected_option: answer.option,
                    payload: answer.payload.clone(),
                    proposal: None,
                    model_proposal: Some(proposal.pin()),
                    note: None,
                };
                candidate
                    .validate_for(&snapshot.request, Actor::User, None)
                    .map_err(|source| StoreError::caused(StoreError::InvalidDecision, source))?;
            }
            crate::user_model::validate_proposal_pins(&transaction, proposal)?;
            let superseded = snapshot
                .model_proposal
                .take()
                .map(|mut previous| {
                    if previous.status == ModelProposalStatus::Proposed {
                        previous.revision = next_proposal_revision(previous.revision)?;
                        previous.status = ModelProposalStatus::Superseded {
                            by: proposal.id,
                            at: proposal.created_at,
                        };
                    }
                    Ok::<_, StoreError>(previous)
                })
                .transpose()?;
            snapshot.model_proposal = Some(proposal.clone());
            let cursor = crate::append_event(
                &transaction,
                &snapshot.request.scope,
                AggregateId::Decision(proposal.decision),
                snapshot.request.revision.get(),
                input.command_id,
                input.actor,
                DomainEvent::DecisionModelProposalRecorded {
                    snapshot: Box::new(snapshot.clone()),
                    proposal: proposal.clone(),
                    superseded: Box::new(superseded),
                    replay_key: key.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(DecisionModelProposalReceipt {
                receipt,
                proposal: proposal.clone(),
            })
        })
    }

    /// Applies a receipt-first human rejection or captured-deadline expiry to the current proposal.
    ///
    /// # Errors
    /// Returns an error when the request is stale, the transition is invalid, the command
    /// conflicts with an existing receipt, or persistence fails.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned proposal transition command supplies the exact immutable payload used for replay checks."
    )]
    pub fn transition_decision_model_proposal(
        &self,
        input: TransitionDecisionModelProposalInput,
    ) -> Result<DecisionModelProposalReceipt, StoreError> {
        let hash = crate::payload_hash("transition_decision_model_proposal", &input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                let proposal = proposal_at_receipt(&transaction, &receipt)?;
                return Ok(DecisionModelProposalReceipt { receipt, proposal });
            }
            let mut snapshot = latest_decision(&transaction, input.decision)?;
            if snapshot.request.state != DecisionState::Open
                || snapshot.request.revision != input.expected_request_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let mut proposal = snapshot
                .model_proposal
                .take()
                .filter(|proposal| proposal.pin() == input.expected_proposal)
                .ok_or(StoreError::RevisionConflict)?;
            if proposal.status != ModelProposalStatus::Proposed {
                return Err(StoreError::InvalidTransition);
            }
            crate::user_model::validate_proposal_pins(&transaction, &proposal)?;
            proposal.revision = next_proposal_revision(proposal.revision)?;
            let event_kind = match input.transition {
                ProposalTerminalTransition::Reject if input.actor == Actor::User => {
                    proposal.status = ModelProposalStatus::Rejected { at: input.at };
                    ProposalTerminalTransition::Reject
                }
                ProposalTerminalTransition::Expire
                    if input.actor == Actor::System && input.at >= proposal.expires_at =>
                {
                    proposal.status = ModelProposalStatus::Expired { at: input.at };
                    ProposalTerminalTransition::Expire
                }
                _ => return Err(StoreError::DecisionNotAuthorized),
            };
            snapshot.model_proposal = Some(proposal.clone());
            let event = match event_kind {
                ProposalTerminalTransition::Reject => DomainEvent::DecisionModelProposalRejected {
                    snapshot: Box::new(snapshot.clone()),
                    proposal: proposal.clone(),
                },
                ProposalTerminalTransition::Expire => DomainEvent::DecisionModelProposalExpired {
                    snapshot: Box::new(snapshot.clone()),
                    proposal: proposal.clone(),
                },
            };
            let cursor = crate::append_event(
                &transaction,
                &snapshot.request.scope,
                AggregateId::Decision(input.decision),
                snapshot.request.revision.get(),
                input.command_id,
                input.actor,
                event,
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(DecisionModelProposalReceipt { receipt, proposal })
        })
    }

    /// Advances a decision to its next persisted route hop.
    ///
    /// # Errors
    ///
    /// Returns an error for stale revisions, unauthorized actors, or invalid route state.
    pub fn advance_decision_route(
        &self,
        input: AdvanceDecisionRouteInput,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = crate::payload_hash(
            "advance_decision_route",
            &(
                input.decision,
                input.expected_revision,
                input.actor,
                input.fence,
                &input.user_override_reason,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let mut record = latest_decision(&transaction, input.decision)?;
            let request = &mut record.request;
            if request.state != DecisionState::Open {
                return Err(StoreError::InvalidTransition);
            }
            if request.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let current = request.current_hop.ok_or(StoreError::InvalidDecision)? as usize;
            let next = current.checked_add(1).ok_or(StoreError::InvalidDecision)?;
            let next_hop = *request
                .route
                .get(next)
                .ok_or(StoreError::InvalidTransition)?;
            let current_holder = request.route[current].holder;
            let is_override = input.actor == Actor::User && current_holder != Actor::User;
            if input.actor == current_holder {
                match (input.actor, input.fence) {
                    (Actor::Seat(seat), Some(fence)) if seat == fence.seat => {
                        crate::validate_fence(&transaction, fence)?;
                    }
                    (Actor::User, None) => {}
                    _ => return Err(StoreError::DecisionNotAuthorized),
                }
                if input.user_override_reason.is_some() {
                    return Err(StoreError::InvalidDecision);
                }
            } else if is_override {
                if input.fence.is_some()
                    || input
                        .user_override_reason
                        .as_deref()
                        .is_none_or(|reason| reason.trim().is_empty())
                {
                    return Err(StoreError::DecisionNotAuthorized);
                }
            } else {
                return Err(StoreError::DecisionNotAuthorized);
            }
            if next_hop.state != DecisionHopState::Waiting {
                return Err(StoreError::InvalidDecisionState);
            }
            let next_revision = request.revision.next().ok_or(StoreError::LimitExceeded)?;
            request.route[current].state = DecisionHopState::Superseded;
            request.route[next].state = DecisionHopState::Current;
            request.route[next].entered_at = Timestamp::now();
            request.current_hop = Some(
                u32::try_from(next)
                    .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            );
            request.revision = next_revision;
            let snapshot = record;
            let scope = snapshot.request.scope.clone();
            let cursor = crate::append_event(
                &transaction,
                &scope,
                AggregateId::Decision(input.decision),
                next_revision.get(),
                input.command_id,
                input.actor,
                DomainEvent::DecisionRouteAdvanced {
                    snapshot: snapshot.clone(),
                    from: current_holder,
                    to: next_hop.holder,
                    user_override_reason: input.user_override_reason,
                },
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records a decision answer and, for `ResolveBlock`, atomically unblocks and queues one wake intent.
    ///
    /// # Errors
    ///
    /// Returns an error for stale state, unauthorized actors, invalid answers, or a changed blocker pin.
    // Keep answer, blocker update, wake intent, event, and receipt in one transaction boundary.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "Answer authorization, decision state, event, wake, and receipt must settle in one transaction."
    )]
    pub fn answer_decision(&self, input: AnswerDecisionInput) -> Result<CommitReceipt, StoreError> {
        let answer = &input.answer;
        let hash = crate::payload_hash(
            "answer_decision",
            &(answer, input.fence, input.continuation_wake),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, answer.command, &hash)? {
                return Ok(receipt);
            }
            let mut snapshot = latest_decision(&transaction, answer.decision)?;
            if snapshot.request.state != DecisionState::Open
                || snapshot.request.revision != answer.expected_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            match answer.origin {
                AnswerOrigin::Automatic { .. } => {
                    let (policy, _) = crate::away::load_presence(&transaction)?;
                    if policy.mode != hull_core::PresenceMode::Away {
                        return Err(StoreError::AutonomyNotEnabled);
                    }
                }
                AnswerOrigin::Manual => {}
            }
            let current_holder = snapshot
                .request
                .current_holder()
                .ok_or(StoreError::InvalidDecision)?;
            let generation = match (answer.actor, input.fence) {
                (Actor::Seat(seat), Some(fence)) if current_holder == Actor::Seat(seat) && fence.seat == seat => {
                    crate::validate_fence(&transaction, fence)?;
                    Some(fence.generation)
                }
                (Actor::User | Actor::System, None) if current_holder == Actor::User => None,
                (Actor::System, Some(fence))
                    if current_holder == Actor::Seat(fence.seat) =>
                {
                    crate::validate_fence(&transaction, fence)?;
                    Some(fence.generation)
                }
                _ => return Err(StoreError::DecisionNotAuthorized),
            };
            answer
                .validate_for(&snapshot.request, current_holder, generation)
                .map_err(|source| StoreError::caused(StoreError::InvalidDecision, source))?;
            if let Some(pin) = answer.model_proposal {
                let mut proposal = snapshot
                    .model_proposal
                    .take()
                    .filter(|proposal| proposal.pin() == pin)
                    .ok_or(StoreError::RevisionConflict)?;
                if proposal.status != ModelProposalStatus::Proposed
                    || proposal.request_revision != answer.expected_revision
                    || proposal.expires_at <= Timestamp::now()
                {
                    return Err(StoreError::RevisionConflict);
                }
                let ModelProposalContent::Suggested(suggestion) = &proposal.content else {
                    return Err(StoreError::InvalidDecision);
                };
                if suggestion.option != answer.selected_option || suggestion.payload != answer.payload {
                    return Err(StoreError::InvalidDecision);
                }
                crate::user_model::validate_proposal_pins(&transaction, &proposal)?;
                proposal.revision = next_proposal_revision(proposal.revision)?;
                proposal.status = ModelProposalStatus::Accepted {
                    at: Timestamp::now(),
                };
                snapshot.model_proposal = Some(proposal);
            } else if let Some(mut proposal) = snapshot.model_proposal.take() {
                if proposal.status == ModelProposalStatus::Proposed {
                    proposal.revision = next_proposal_revision(proposal.revision)?;
                    proposal.status = ModelProposalStatus::Invalidated {
                        reason: "decision answered without accepting this proposal".into(),
                        at: Timestamp::now(),
                    };
                }
                snapshot.model_proposal = Some(proposal);
            }
            let resolves_block = matches!(answer.payload, hull_core::DecisionResponsePayload::ResolveBlock { .. });
            if resolves_block != input.continuation_wake.is_some() {
                return Err(StoreError::InvalidDecision);
            }
            if resolves_block {
                validate_pinned_blocker(&transaction, &snapshot)?;
            }
            let next_revision = snapshot
                .request
                .revision
                .next()
                .ok_or(StoreError::LimitExceeded)?;
            snapshot.request.state = DecisionState::Answered;
            snapshot.request.current_hop = None;
            for hop in &mut snapshot.request.route {
                if hop.state == DecisionHopState::Current {
                    hop.state = DecisionHopState::Answered;
                } else if hop.state == DecisionHopState::Waiting {
                    hop.state = DecisionHopState::Superseded;
                }
            }
            snapshot.request.revision = next_revision;
            let scope = snapshot.request.scope.clone();
            let decision_cursor = crate::append_event(
                &transaction,
                &scope,
                AggregateId::Decision(answer.decision),
                next_revision.get(),
                answer.command,
                answer.actor,
                DomainEvent::DecisionAnswered {
                    snapshot: Box::new(snapshot.clone()),
                    answer: answer.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, decision_cursor)?;
            let mut last = decision_cursor;
            if resolves_block {
                let pin = snapshot.blocker_pin.ok_or(StoreError::DecisionBlockerChanged)?;
                let wake = input.continuation_wake.ok_or(StoreError::InvalidDecision)?;
                let changed = transaction.execute(
                    "UPDATE queue_items SET blocked_reason=NULL,version=version+1
                     WHERE id=?1 AND task_id=?2 AND state='pending' AND blocked_reason IS NOT NULL AND version=?3 AND owner=?4",
                    params![
                        pin.item.to_string(), pin.task.to_string(),
                        i64::try_from(pin.queue_version).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                        pin.owner.to_string(),
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::DecisionBlockerChanged);
                }
                let queue_version = crate::next_aggregate_version(
                    &transaction,
                    "queue_item",
                    &pin.item.to_string(),
                )?;
                crate::append_event(
                    &transaction,
                    &scope,
                    AggregateId::QueueItem(pin.item),
                    queue_version,
                    answer.command,
                    answer.actor,
                    DomainEvent::ObligationUnblocked { task: pin.task, item: pin.item },
                )?;
                transaction.execute(
                    "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
                    params![wake.to_string(), scope.project().to_string(), pin.task.to_string(), pin.owner.to_string()],
                )?;
                last = crate::append_event(
                    &transaction,
                    &scope,
                    AggregateId::Task(pin.task),
                    crate::next_aggregate_version(&transaction, "task", &pin.task.to_string())?,
                    answer.command,
                    answer.actor,
                    DomainEvent::WakeRequested { wake, task: pin.task },
                )?;
            }
            let receipt = CommitReceipt {
                command_id: answer.command,
                first_cursor: Some(decision_cursor),
                last_cursor: Some(last),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Cancels an open decision with a durable reason and actor-bound receipt.
    ///
    /// # Errors
    ///
    /// Returns an error for stale state, unauthorized actors, or an empty cancellation reason.
    pub fn cancel_decision(&self, input: CancelDecisionInput) -> Result<CommitReceipt, StoreError> {
        let hash = crate::payload_hash(
            "cancel_decision",
            &(
                input.decision,
                input.expected_revision,
                input.actor,
                input.fence,
                &input.reason,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            if input.reason.trim().is_empty() {
                return Err(StoreError::InvalidDecision);
            }
            let mut snapshot = latest_decision(&transaction, input.decision)?;
            if snapshot.request.state != DecisionState::Open {
                return Err(StoreError::InvalidTransition);
            }
            if snapshot.request.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            authorize_cancel(&transaction, &snapshot, input.actor, input.fence)?;
            let revision = snapshot
                .request
                .revision
                .next()
                .ok_or(StoreError::LimitExceeded)?;
            snapshot.request.state = DecisionState::Cancelled;
            snapshot.request.current_hop = None;
            for hop in &mut snapshot.request.route {
                if matches!(
                    hop.state,
                    DecisionHopState::Current | DecisionHopState::Waiting
                ) {
                    hop.state = DecisionHopState::Superseded;
                }
            }
            snapshot.request.revision = revision;
            let cursor = crate::append_event(
                &transaction,
                &snapshot.request.scope,
                AggregateId::Decision(input.decision),
                revision.get(),
                input.command_id,
                input.actor,
                DomainEvent::DecisionCancelled {
                    snapshot: snapshot.clone(),
                    reason: input.reason,
                },
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads one fixed-high-water inbox page for the trusted authorized project set.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, unauthorized projects, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_inbox_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        filter: DecisionInboxFilter,
        cursor: Option<DecisionInboxCursor>,
        limit: usize,
    ) -> Result<DecisionInboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let high_water = match &cursor {
                Some(cursor) => {
                    validate_context_cursor(
                        &transaction,
                        actor,
                        &projects,
                        cursor.high_water,
                        cursor.actor == actor
                            && cursor.authorized_projects == projects
                            && cursor.filter == filter,
                    )?;
                    if let Some(after) = &cursor.after {
                        validate_inbox_after(
                            &transaction,
                            &projects,
                            actor,
                            filter,
                            cursor.high_water,
                            after,
                        )?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after.as_ref());
            let mut decisions = Vec::new();
            for project in &projects {
                decisions.extend(load_inbox_project(
                    &transaction,
                    *project,
                    actor,
                    filter,
                    high_water,
                    after,
                    limit.saturating_add(1),
                )?);
            }
            decisions.sort_by(inbox_order);
            let has_more = decisions.len() > limit;
            decisions.truncate(limit);
            for snapshot in &mut decisions {
                resolve_read_proposal_status(&transaction, snapshot)?;
            }
            let next = if has_more {
                decisions.last().map(|snapshot| DecisionInboxCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    filter,
                    high_water,
                    after: Some(DecisionInboxAfter {
                        urgency: snapshot.request.urgency,
                        created_at: snapshot.request.created_at,
                        decision: snapshot.request.id,
                    }),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionInboxPage {
                decisions,
                high_water,
                next,
            })
        })
    }

    /// Reads a bounded, actor/project-context-bound event history for one decision.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, an unauthorized project, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_history_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        decision: DecisionId,
        cursor: Option<DecisionHistoryCursor>,
        limit: usize,
    ) -> Result<DecisionHistoryPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        if !projects.contains(&project) {
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let high_water = match &cursor {
                Some(cursor) => {
                    if cursor.actor != actor
                        || cursor.authorized_projects != projects
                        || cursor.project != project
                        || cursor.decision != decision
                    {
                        return Err(StoreError::InvalidDecisionCursor);
                    }
                    validate_high_water(&transaction, cursor.high_water)?;
                    if let Some(after) = cursor.after {
                        validate_history_after(
                            &transaction,
                            project,
                            decision,
                            cursor.high_water,
                            after,
                        )?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            let query_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let rows = {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events
                     WHERE project_id=?1 AND cursor<=?2 AND cursor>?3
                       AND json_extract(payload,'$.aggregate.kind')='decision'
                       AND json_extract(payload,'$.aggregate.id')=?4
                     ORDER BY cursor LIMIT ?5",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        i64::try_from(high_water.get()).map_err(|source| StoreError::caused(
                            StoreError::LimitExceeded,
                            source
                        ))?,
                        i64::try_from(after.map_or(0, EventCursor::get)).map_err(|source| {
                            StoreError::caused(StoreError::LimitExceeded, source)
                        })?,
                        decision.to_string(),
                        query_limit,
                    ],
                    |row| row.get::<_, String>(0),
                )?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut events = rows
                .into_iter()
                .map(|json| serde_json::from_str(&json).map_err(StoreError::from))
                .collect::<Result<Vec<EventEnvelope>, _>>()?;
            let has_more = events.len() > limit;
            events.truncate(limit);
            let next = if has_more {
                events.last().map(|event| DecisionHistoryCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    project,
                    decision,
                    high_water,
                    after: Some(event.cursor),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionHistoryPage {
                events,
                high_water,
                next,
            })
        })
    }

    /// Reads generic notification metadata from decision events without exposing decision content.
    ///
    /// Event enumeration is frozen at the cursor high-water. Eligibility is recomputed as current
    /// descriptive state and is not a dispatch authorization or acknowledgement.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, unauthorized projects, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_outbox_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        cursor: Option<DecisionOutboxCursor>,
        limit: usize,
    ) -> Result<DecisionOutboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let high_water = match &cursor {
                Some(cursor) => {
                    if cursor.actor != actor || cursor.authorized_projects != projects {
                        return Err(StoreError::InvalidDecisionCursor);
                    }
                    validate_high_water(&transaction, cursor.high_water)?;
                    if let Some(after) = cursor.after {
                        validate_event_after(&transaction, &projects, cursor.high_water, after)?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            let mut scanned = Vec::new();
            let per_project_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            for project in &projects {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events
                     WHERE project_id=?1 AND cursor<=?2 AND cursor>?3
                       AND json_extract(payload,'$.aggregate.kind')='decision'
                     ORDER BY cursor LIMIT ?4",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        i64::try_from(high_water.get()).map_err(|source| StoreError::caused(
                            StoreError::LimitExceeded,
                            source
                        ))?,
                        i64::try_from(after.map_or(0, EventCursor::get)).map_err(|source| {
                            StoreError::caused(StoreError::LimitExceeded, source)
                        })?,
                        per_project_limit,
                    ],
                    |row| row.get::<_, String>(0),
                )?;
                for row in rows {
                    scanned.push(serde_json::from_str::<EventEnvelope>(&row?)?);
                }
            }
            scanned.sort_by_key(|event| event.cursor);
            let has_more = scanned.len() > limit;
            let last_scanned = scanned
                .get(limit.saturating_sub(1))
                .map(|event| event.cursor);
            scanned.truncate(limit);
            let mut notifications = Vec::new();
            for event in &scanned {
                if let Some(notification) = notification_for_event(&transaction, event)? {
                    notifications.push(notification);
                }
            }
            let next = if has_more {
                last_scanned.map(|after| DecisionOutboxCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    high_water,
                    after: Some(after),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionOutboxPage {
                notifications,
                high_water,
                next,
            })
        })
    }
}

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
