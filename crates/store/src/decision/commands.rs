use super::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CreateDecisionInput,
    DecisionModelProposalReceipt, ProposalTerminalTransition, RecordDecisionModelProposalInput,
    TransitionDecisionModelProposalInput, UserModelProposal, authorize_cancel, latest_decision,
    next_proposal_revision, proposal_at_receipt, proposal_from_receipt,
    replay_key_matches_proposal, save_snapshot, validate_pinned_blocker,
};
use crate::{CommitReceipt, Store, StoreError};
use hull_core::{
    Actor, AggregateId, AnswerOrigin, AttemptState, CommandId, DecisionHopState,
    DecisionQuestionKind, DecisionRevision, DecisionSnapshot, DecisionState, DomainEvent,
    EventCursor, Generation, ModelProposalContent, ModelProposalStatus, ModelScope, OwnerFence,
    RunState, Timestamp, WakeId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Atomically interrupts an active generation, records its typed stop reason, and creates the
    /// corresponding user-routed inbox decision.
    ///
    /// # Errors
    ///
    /// Returns an error for stale ownership, active or uncertain effects, invalid decision data,
    /// or persistence failure. Reusing the same command and payload replays the original receipt.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_lines,
        reason = "The immutable input is hashed and persisted by one atomic transaction whose checks and receipt must stay together."
    )]
    pub fn stop_run_with_decision(
        &self,
        input: super::StopRunWithDecisionInput,
        operation: &crate::ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, input.run)?;
        let hash = crate::payload_hash(
            "stop_run_with_decision",
            &(
                input.run,
                input.attempt,
                input.reason,
                input.fence,
                &input.decision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::execution::validate_operation_run(
                &transaction,
                input.run,
                operation.project(),
            )?;
            if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }

            let request = &input.decision;
            if request.state != DecisionState::Open
                || request.revision != DecisionRevision::FIRST
                || request.current_hop != Some(0)
                || request.route.len() != 1
                || request.route.first().is_none_or(|hop| {
                    hop.state != DecisionHopState::Current || hop.holder != Actor::User
                })
                || request
                    .route
                    .iter()
                    .skip(1)
                    .any(|hop| hop.state != DecisionHopState::Waiting)
                || request.question_kind != DecisionQuestionKind::Choose
                || request.origin.task.is_some()
                || request.origin.obligation.is_some()
                || request.origin.requester != input.fence.seat
                || request.origin.requester_generation != input.fence.generation
                || request.scope.project() != operation.project()
                || request.blocked.count != 0
                || !request.blocked.items.is_empty()
                || request
                    .response_options
                    .iter()
                    .any(|option| option.response != hull_core::DecisionResponseKind::Choose)
            {
                return Err(StoreError::InvalidDecisionState);
            }
            let decision_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decision_snapshots WHERE decision_id=?1)",
                [request.id.to_string()],
                |row| row.get(0),
            )?;
            if decision_exists {
                return Err(StoreError::DecisionAlreadyExists);
            }
            request
                .validate()
                .map_err(|_| StoreError::InvalidDecision)?;
            crate::validate_seat_membership(
                &transaction,
                operation.project(),
                input.fence.seat,
            )?;
            crate::validate_run_owner_fence(&transaction, input.run, input.fence)?;

            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    rusqlite::params![input.run.to_string(), input.attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((attempt_state, owner_seat, owner_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let attempt_fence = OwnerFence::new(
                crate::parse_id(&owner_seat)?,
                Generation::new(
                    u64::try_from(owner_generation)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                )
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            if attempt_fence != input.fence
                || crate::parse_attempt_state(&attempt_state)? != AttemptState::Running
            {
                return Err(StoreError::InvalidTransition);
            }
            let unresolved_effect: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
                [input.run.to_string()],
                |row| row.get(0),
            )?;
            if unresolved_effect {
                return Err(StoreError::InvalidTransition);
            }

            let context = crate::load_run_context(&transaction, input.run)?;
            if request.scope != context.scope {
                return Err(StoreError::InvalidDecisionState);
            }
            crate::validate_scope_parents(&transaction, &request.scope)?;

            let changed = transaction.execute(
                "UPDATE attempts SET state='interrupted' WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                rusqlite::params![input.run.to_string(), input.attempt.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::InvalidTransition);
            }
            let attempt_cursor = crate::append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(input.attempt),
                crate::next_aggregate_version(
                    &transaction,
                    "attempt",
                    &input.attempt.to_string(),
                )?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::AttemptTransitioned {
                    run: input.run,
                    attempt: input.attempt,
                    state: AttemptState::Interrupted,
                },
            )?;

            let changed = transaction.execute(
                "UPDATE runs SET state='interrupted' WHERE id=?1 AND state='running'",
                [input.run.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::InvalidTransition);
            }
            super::super::routine::occurrence_run_transition(
                &transaction,
                context.scope.project(),
                input.run,
                RunState::Interrupted,
                Timestamp::now(),
            )?;
            crate::append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(input.run),
                crate::next_aggregate_version(
                    &transaction,
                    "run",
                    &input.run.to_string(),
                )?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::RunTransitioned {
                    run: input.run,
                    state: RunState::Interrupted,
                },
            )?;
            crate::append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(input.run),
                crate::next_aggregate_version(
                    &transaction,
                    "run",
                    &input.run.to_string(),
                )?,
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::RunStopRecorded {
                    run: input.run,
                    attempt: input.attempt,
                    reason: input.reason,
                },
            )?;
            let snapshot = DecisionSnapshot {
                request: request.clone(),
                blocker_pin: None,
                source_run: Some(input.run),
                model_proposal: None,
            };
            let decision_cursor = crate::append_event(
                &transaction,
                &request.scope,
                AggregateId::Decision(request.id),
                request.revision.get(),
                input.command_id,
                Actor::Seat(input.fence.seat),
                DomainEvent::DecisionCreated {
                    snapshot: snapshot.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, decision_cursor)?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(attempt_cursor),
                last_cursor: Some(decision_cursor),
                task: Some(context.task),
                queue_item: None,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists a validated first decision request and its immutable blocker pin.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid request state, project/work scope, actor/fence, or persistence.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned command is hashed and persisted as one immutable receipt input."
    )]
    pub fn create_decision(&self, input: CreateDecisionInput) -> Result<CommitReceipt, StoreError> {
        super::create::create_decision(self, &input)
    }

    /// Persists a decision only while the exact asking attempt still holds its owner fence.
    ///
    /// # Errors
    ///
    /// Returns an error for stale run or owner authority, invalid decision state, or persistence.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned command is hashed and persisted as one immutable receipt input."
    )]
    pub fn create_decision_for_run(
        &self,
        input: super::CreateDecisionForRunInput,
        operation: &crate::ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        super::create::create_decision_for_run(self, input, operation)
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
            let scope = snapshot.request.scope;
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
                    let (policy, _) = crate::away::load_presence(&transaction, None)?;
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
            let resolves_block = snapshot.blocker_pin.is_some();
            let resumes_source_run = snapshot.source_run.is_some();
            let needs_continuation_wake = resolves_block || resumes_source_run;
            if needs_continuation_wake != input.continuation_wake.is_some() {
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
            let scope = snapshot.request.scope;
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
            }
            if let Some(wake) = input.continuation_wake {
                let (task, owner) = if let Some(pin) = snapshot.blocker_pin {
                    (pin.task, pin.owner)
                } else {
                    (
                        snapshot.request.origin.task.ok_or(StoreError::InvalidDecision)?,
                        snapshot.request.origin.requester,
                    )
                };
                transaction.execute(
                    "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state,continuation_context) VALUES(?1,?2,?3,?4,'pending',?5)",
                    params![
                        wake.to_string(),
                        scope.project().to_string(),
                        task.to_string(),
                        owner.to_string(),
                        decision_answer_context(&snapshot, answer)?,
                    ],
                )?;
                last = crate::append_event(
                    &transaction,
                    &scope,
                    AggregateId::Task(task),
                    crate::next_aggregate_version(&transaction, "task", &task.to_string())?,
                    answer.command,
                    answer.actor,
                    DomainEvent::WakeRequested { wake, task },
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
                input.continuation_wake,
            ),
        )?;
        let legacy_hash = if input.continuation_wake.is_none() {
            Some(crate::payload_hash(
                "cancel_decision",
                &(
                    input.decision,
                    input.expected_revision,
                    input.actor,
                    input.fence,
                    &input.reason,
                ),
            )?)
        } else {
            None
        };
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = crate::replay_receipt_with_legacy_hash(
                &transaction,
                input.command_id,
                &hash,
                legacy_hash.as_ref(),
            )? {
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
            let resolves_block = snapshot.blocker_pin.is_some();
            if resolves_block != input.continuation_wake.is_some() {
                return Err(StoreError::InvalidDecision);
            }
            if resolves_block {
                validate_pinned_blocker(&transaction, &snapshot)?;
            }
            let continuation_context = if resolves_block {
                decision_cancellation_context(&snapshot, &input.reason)?
            } else {
                None
            };
            cancel_decision_snapshot(&mut snapshot)?;
            let revision = snapshot.request.revision;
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
            let mut last = cursor;
            if resolves_block {
                last = append_cancelled_block_wake(
                    &transaction,
                    &snapshot,
                    input.command_id,
                    input.actor,
                    input.continuation_wake,
                    continuation_context.as_deref(),
                )?;
            }
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(last),
                task: snapshot.request.origin.task,
                queue_item: snapshot.request.origin.obligation,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn cancel_decision_snapshot(snapshot: &mut DecisionSnapshot) -> Result<(), StoreError> {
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
    Ok(())
}

fn append_cancelled_block_wake(
    transaction: &rusqlite::Transaction<'_>,
    snapshot: &DecisionSnapshot,
    command_id: CommandId,
    actor: Actor,
    wake: Option<WakeId>,
    continuation_context: Option<&str>,
) -> Result<EventCursor, StoreError> {
    let pin = snapshot
        .blocker_pin
        .ok_or(StoreError::DecisionBlockerChanged)?;
    let wake = wake.ok_or(StoreError::InvalidDecision)?;
    let changed = transaction.execute(
        "UPDATE queue_items SET blocked_reason=NULL,version=version+1
         WHERE id=?1 AND task_id=?2 AND state='pending' AND blocked_reason IS NOT NULL AND version=?3 AND owner=?4",
        params![
            pin.item.to_string(),
            pin.task.to_string(),
            i64::try_from(pin.queue_version)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            pin.owner.to_string(),
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::DecisionBlockerChanged);
    }
    let queue_version =
        crate::next_aggregate_version(transaction, "queue_item", &pin.item.to_string())?;
    crate::append_event(
        transaction,
        &snapshot.request.scope,
        AggregateId::QueueItem(pin.item),
        queue_version,
        command_id,
        actor,
        DomainEvent::ObligationUnblocked {
            task: pin.task,
            item: pin.item,
        },
    )?;
    transaction.execute(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state,continuation_context) VALUES(?1,?2,?3,?4,'pending',?5)",
        params![
            wake.to_string(),
            snapshot.request.scope.project().to_string(),
            pin.task.to_string(),
            pin.owner.to_string(),
            continuation_context,
        ],
    )?;
    crate::append_event(
        transaction,
        &snapshot.request.scope,
        AggregateId::Task(pin.task),
        crate::next_aggregate_version(transaction, "task", &pin.task.to_string())?,
        command_id,
        actor,
        DomainEvent::WakeRequested {
            wake,
            task: pin.task,
        },
    )
}

fn decision_answer_context(
    snapshot: &DecisionSnapshot,
    answer: &hull_core::DecisionAnswer,
) -> Result<Option<String>, StoreError> {
    let Some(option) = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option)
    else {
        return Err(StoreError::InvalidDecision);
    };
    let context = serde_json::json!({
        "question": &snapshot.request.question,
        "selected_option": &option.label,
        "response": &answer.payload,
        "note": &answer.note,
    });
    serde_json::to_string(&context)
        .map(Some)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn decision_cancellation_context(
    snapshot: &DecisionSnapshot,
    reason: &str,
) -> Result<Option<String>, StoreError> {
    let context = serde_json::json!({
        "kind": "cancelled",
        "decision": snapshot.request.id,
        "question": &snapshot.request.question,
        "reason": reason,
        "answer_supplied": false,
        "safe_next_step": "Do not infer an answer. Reassess whether the task can safely continue; otherwise ask a new question or report what is blocked.",
    });
    serde_json::to_string(&context)
        .map(Some)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}
