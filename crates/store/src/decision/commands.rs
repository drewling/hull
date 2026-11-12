use super::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, latest_decision,
    save_snapshot, validate_pinned_blocker,
};
use crate::{Store, StoreError};
use hull_core::{
    Actor, AnswerOrigin, DecisionHopState, DecisionQuestionKind, DecisionRevision,
    DecisionSnapshot, DecisionState, DomainEvent, RunState, Scope, Timestamp,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

impl Store {
    /// Atomically interrupts an active generation, records its typed stop reason, and creates the
    /// corresponding user-routed inbox decision.
    ///
    /// # Errors
    ///
    /// Returns an error for stale ownership, invalid decision data,
    /// or persistence failure.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "The Store command boundary accepts one owned request for atomic validation and persistence."
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "Stopping a run and recording its user-routed decision form one immediate transaction."
    )]
    pub fn stop_run_with_decision(
        &self,
        input: super::StopRunWithDecisionInput,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = crate::load_run_context(&transaction, input.run)?;
            let project = context.project().ok_or(StoreError::ProjectNotFound)?;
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
                || request.origin.requester != input.owner
                || request.scope.project() != project
                || !request.blocked.items.is_empty()
                || request
                    .response_options
                    .iter()
                    .any(|option| option.response != hull_core::DecisionResponseKind::Choose)
            {
                return Err(StoreError::InvalidDecisionState);
            }
            let decision_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE decision_id=?1)",
                [request.id.to_string()],
                |row| row.get(0),
            )?;
            if decision_exists {
                return Err(StoreError::DecisionAlreadyExists);
            }
            request
                .validate()
                .map_err(|_| StoreError::InvalidDecision)?;
            crate::validate_seat_membership(&transaction, project, input.owner)?;
            let attempt_project = crate::validate_run_attempt_owner(
                &transaction,
                input.run,
                input.attempt,
                input.owner,
            )?;
            if attempt_project != project {
                return Err(StoreError::ProjectNotFound);
            }

            if request.scope != Scope::of_project(project) {
                return Err(StoreError::InvalidDecisionState);
            }
            crate::validate_scope_parents(&transaction, &request.scope)?;

            crate::runs::end_run(
                &transaction,
                input.command_id,
                &context,
                RunState::Interrupted,
                None,
            )?;
            crate::append_run_event(
                &transaction,
                &context,
                input.command_id,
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
            };
            let decision_cursor = crate::append_event(
                &transaction,
                &request.scope,
                Actor::Seat(input.owner),
                DomainEvent::DecisionCreated {
                    snapshot: snapshot.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, decision_cursor)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Persists a validated first decision request and its immutable blocker pin.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid request state, project/work scope, actor/owner, or persistence.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "A decision command is submitted as one owned request at the Store boundary."
    )]
    pub fn create_decision(&self, input: CreateDecisionInput) -> Result<(), StoreError> {
        super::create::create_decision(self, &input)
    }

    /// Persists a decision only while the exact asking attempt is still active for its owner.
    ///
    /// # Errors
    ///
    /// Returns an error for stale run or owner authority, invalid decision state, or persistence.
    pub fn create_decision_for_run(
        &self,
        input: super::CreateDecisionForRunInput,
    ) -> Result<(), StoreError> {
        super::create::create_decision_for_run(self, input)
    }

    /// Advances a decision to its next persisted route hop.
    ///
    /// # Errors
    ///
    /// Returns an error for stale revisions, unauthorized actors, or invalid route state.
    pub fn advance_decision_route(
        &self,
        input: AdvanceDecisionRouteInput,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut record = latest_decision(&transaction, input.decision)?;
            let request = &mut record.request;
            if request.state != DecisionState::Open {
                return Err(StoreError::InvalidTransition);
            }
            if request.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let current_hop = request.current_hop.ok_or(StoreError::InvalidDecision)?;
            let current = usize::try_from(current_hop).map_err(|_| StoreError::InvalidDecision)?;
            let current_route_hop = request
                .route
                .get(current)
                .ok_or(StoreError::InvalidDecision)?;
            let current_holder = current_route_hop.holder;
            let next = current.checked_add(1).ok_or(StoreError::InvalidDecision)?;
            let next_hop = *request
                .route
                .get(next)
                .ok_or(StoreError::InvalidTransition)?;
            let is_override = input.actor == Actor::User && current_holder != Actor::User;
            if input.actor == current_holder {
                match (input.actor, input.owner) {
                    (Actor::Seat(seat), Some(owner)) if seat == owner => {
                        crate::validate_seat_membership(
                            &transaction,
                            request.scope.project(),
                            seat,
                        )?;
                    }
                    (Actor::User, None) => {}
                    _ => return Err(StoreError::DecisionNotAuthorized),
                }
                if input.user_override_reason.is_some() {
                    return Err(StoreError::InvalidDecision);
                }
            } else if is_override {
                if input.owner.is_some()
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
            if is_override && let Some(reason) = input.user_override_reason.as_deref() {
                let evidence_id = hull_core::EventId::new();
                crate::user_profile::record_decision_evidence(
                    &transaction,
                    hull_core::ProfileEvidenceSource::Override(input.decision),
                    evidence_id,
                    format!(
                        "Question: {}\nUser override: {}",
                        crate::user_profile::bounded_evidence_field(
                            &snapshot.request.question,
                            768
                        ),
                        crate::user_profile::bounded_evidence_field(reason, 1024),
                    ),
                )?;
            }
            let scope = snapshot.request.scope;
            let cursor = crate::append_event(
                &transaction,
                &scope,
                input.actor,
                DomainEvent::DecisionRouteAdvanced {
                    snapshot: snapshot.clone(),
                    from: current_holder,
                    to: next_hop.holder,
                    user_override_reason: input.user_override_reason,
                },
            )?;
            save_snapshot(&transaction, &snapshot, cursor)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Records a decision answer and, for `ResolveBlock`, atomically unblocks and queues one wake intent.
    ///
    /// # Errors
    ///
    /// Returns an error for stale state, unauthorized actors, invalid answers, or a changed blocker pin.
    // Keep answer, blocker update, wake intent, and event in one transaction boundary.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "The answer command is validated and committed as one owned transaction request."
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "Answer authorization, decision state, event, and wake must settle in one transaction."
    )]
    pub fn answer_decision(&self, input: AnswerDecisionInput) -> Result<(), StoreError> {
        let answer = &input.answer;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut snapshot = latest_decision(&transaction, answer.decision)?;
            if snapshot.request.state != DecisionState::Open
                || snapshot.request.revision != answer.expected_revision
            {
                return acknowledge_answer_retry(&transaction, &snapshot, &input);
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
            match (answer.actor, input.owner) {
                (Actor::Seat(seat), Some(owner)) if current_holder == Actor::Seat(seat) && owner == seat => {
                    crate::validate_seat_membership(
                        &transaction,
                        snapshot.request.scope.project(),
                        seat,
                    )?;
                }
                (Actor::User | Actor::System, None) if current_holder == Actor::User => {}
                (Actor::System, Some(owner))
                    if current_holder == Actor::Seat(owner) =>
                {
                    crate::validate_seat_membership(
                        &transaction,
                        snapshot.request.scope.project(),
                        owner,
                    )?;
                }
                _ => return Err(StoreError::DecisionNotAuthorized),
            }
            answer
                .validate_for(&snapshot.request, current_holder)
                .map_err(|source| StoreError::caused(StoreError::InvalidDecision, source))?;
            let resolves_block = snapshot.blocker_pin.is_some();
            // Stop decisions have a source run but no task. Answering one only acknowledges it.
            let resumes_source_run =
                snapshot.source_run.is_some() && snapshot.request.origin.task.is_some();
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
                answer.actor,
                DomainEvent::DecisionAnswered {
                    snapshot: Box::new(snapshot.clone()),
                    answer: answer.clone(),
                },
            )?;
            save_snapshot(&transaction, &snapshot, decision_cursor)?;
            if answer.actor == Actor::User && answer.origin == hull_core::AnswerOrigin::Manual {
                let option = snapshot.request.response_options.iter()
                    .find(|option| option.id == answer.selected_option)
                    .ok_or(StoreError::InvalidDecision)?;
                let evidence_id = hull_core::EventId::new();
                let payload = serde_json::to_string(&answer.payload)?;
                crate::user_profile::record_decision_evidence(
                    &transaction,
                    hull_core::ProfileEvidenceSource::Answer(answer.decision),
                    evidence_id,
                    format!("Question: {}\nChoice: {}\nAnswer: {}\nReason: {}",
                        crate::user_profile::bounded_evidence_field(&snapshot.request.question, 384),
                        crate::user_profile::bounded_evidence_field(&option.label, 256),
                        crate::user_profile::bounded_evidence_field(&payload, 768),
                        crate::user_profile::bounded_evidence_field(answer.note.as_deref().unwrap_or(""), 512),
                    ),
                )?;
            }
            if resolves_block {
                let pin = snapshot.blocker_pin.ok_or(StoreError::DecisionBlockerChanged)?;
                let changed = transaction.execute(
                    "UPDATE tasks SET blocked_reason=NULL
                     WHERE id=?1 AND state='pending' AND blocked_reason IS NOT NULL AND owner=?2",
                    params![
                        pin.task.to_string(), pin.owner.to_string(),
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::DecisionBlockerChanged);
                }

                crate::append_event(
                    &transaction,
                    &scope,
                    answer.actor,
                    DomainEvent::TaskUnblocked { task: pin.task },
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
                crate::append_event(
                    &transaction,
                    &scope,
                    answer.actor,
                    DomainEvent::WakeRequested { wake, task },
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

fn acknowledge_answer_retry(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    input: &AnswerDecisionInput,
) -> Result<(), StoreError> {
    let record: Option<(i64, String)> = transaction.query_row(
        "SELECT cursor,payload FROM events WHERE project_id=?1 AND decision_id=?2 ORDER BY cursor DESC LIMIT 1",
        params![snapshot.request.scope.project().to_string(), input.answer.decision.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((cursor, payload)) = record else {
        return Err(StoreError::RevisionConflict);
    };
    let event: hull_core::EventEnvelope = serde_json::from_str(&payload)?;
    let DomainEvent::DecisionAnswered {
        answer,
        snapshot: answered,
    } = event.event
    else {
        return Err(StoreError::RevisionConflict);
    };
    if answer.command != input.answer.command {
        return Err(StoreError::RevisionConflict);
    }
    let holder = answered
        .request
        .route
        .iter()
        .find(|hop| hop.state == DecisionHopState::Answered)
        .map(|hop| hop.holder);
    let owner_matches = match (answer.actor, holder, input.owner) {
        (Actor::Seat(seat), Some(Actor::Seat(holder)), Some(owner)) => {
            seat == holder && owner == seat
        }
        (Actor::User | Actor::System, Some(Actor::User), None) => true,
        (Actor::System, Some(Actor::Seat(holder)), Some(owner)) => owner == holder,
        _ => false,
    };
    let mut wake = None;
    if answered.blocker_pin.is_some()
        || (answered.source_run.is_some() && answered.request.origin.task.is_some())
    {
        let mut statement = transaction
            .prepare("SELECT payload FROM events WHERE cursor>?1 ORDER BY cursor ASC LIMIT 2")?;
        let events = statement.query_map([cursor], |row| row.get::<_, String>(0))?;
        for payload in events {
            let next: hull_core::EventEnvelope = serde_json::from_str(&payload?)?;
            match next.event {
                DomainEvent::TaskUnblocked { .. } => {}
                DomainEvent::WakeRequested { wake: recorded, .. } => {
                    wake = Some(recorded);
                    break;
                }
                _ => break,
            }
        }
    }
    if answer == input.answer && owner_matches && wake == input.continuation_wake {
        Ok(())
    } else {
        Err(StoreError::CommandPayloadConflict)
    }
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
