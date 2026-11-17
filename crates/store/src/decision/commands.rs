use super::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, latest_decision,
    save_snapshot, validate_pinned_blocker,
};
use crate::{Store, StoreError};
use hull_core::{
    Actor, AnswerOrigin, DecisionHopState, DecisionQuestionKind, DecisionRevision, DecisionScope,
    DecisionSnapshot, DecisionSource, DecisionState, RunState, Scope, Timestamp,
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
                || request.scope.project() != Some(project)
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

            if request.scope != DecisionScope::Project(Scope::of_project(project)) {
                return Err(StoreError::InvalidDecisionState);
            }
            crate::validate_scope_parents(&transaction, &Scope::of_project(project))?;

            crate::runs::end_run(&transaction, &context, RunState::Interrupted, None)?;
            let snapshot = DecisionSnapshot {
                request: request.clone(),
                blocker_pin: None,
                source: Some(DecisionSource::Run {
                    run: input.run,
                    attempt: input.attempt,
                }),
            };
            save_snapshot(&transaction, &snapshot)?;
            super::append_decision_activity(
                &transaction,
                &snapshot,
                Actor::Seat(input.owner),
                super::DecisionActivity::Opened,
            )?;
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
                        super::validate_decision_seat(&transaction, request.scope, seat)?;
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
                    &format!(
                        "Question: {}\nUser override: {}",
                        crate::user_profile::bounded_evidence_field(
                            &snapshot.request.question,
                            768
                        ),
                        crate::user_profile::bounded_evidence_field(reason, 1024),
                    ),
                )?;
            }
            save_snapshot(&transaction, &snapshot)?;
            let activity_id = super::append_decision_activity(
                &transaction,
                &snapshot,
                input.actor,
                super::DecisionActivity::Routed {
                    reason: input.user_override_reason.as_deref(),
                },
            )?;
            if let Some(reason) = input.user_override_reason {
                transaction.execute(
                    "UPDATE decisions SET override_reasons_json=json_insert(override_reasons_json,'$[#]',json_object('activity_id',?2,'reason',?3)) WHERE decision_id=?1",
                    params![input.decision.to_string(), activity_id, reason],
                )?;
            }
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
    pub fn answer_decision(&self, input: AnswerDecisionInput) -> Result<(), StoreError> {
        self.answer_decision_inner(input, None)
    }

    /// Answers from a live project-free tool invocation, atomically checking its authority.
    ///
    /// # Errors
    /// Returns an error when the run, answer, or Away policy is no longer valid.
    pub fn answer_decision_from_host_run(
        &self,
        input: AnswerDecisionInput,
        source: DecisionSource,
        owner: hull_core::SeatId,
    ) -> Result<(), StoreError> {
        self.answer_decision_inner(input, Some((source, owner, false)))
    }

    /// Answers a project decision from a verified live tool invocation.
    ///
    /// # Errors
    /// Returns an error if the call, owner, decision, or Away policy is invalid.
    pub fn answer_project_decision_from_run(
        &self,
        input: AnswerDecisionInput,
        source: DecisionSource,
        owner: hull_core::SeatId,
    ) -> Result<(), StoreError> {
        self.answer_decision_inner(input, Some((source, owner, true)))
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "The answer command is validated and committed as one owned transaction request."
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "Answer authorization, decision state, event, and wake must settle in one transaction."
    )]
    fn answer_decision_inner(
        &self,
        input: AnswerDecisionInput,
        source_run: Option<(DecisionSource, hull_core::SeatId, bool)>,
    ) -> Result<(), StoreError> {
        let answer = &input.answer;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut snapshot = latest_decision(&transaction, answer.decision)?;
            let host_automatic = snapshot.request.scope == DecisionScope::Host
                && matches!(answer.origin, AnswerOrigin::Automatic { .. });
            let project_automatic = matches!(snapshot.request.scope, DecisionScope::Project(_))
                && matches!(answer.origin, AnswerOrigin::Automatic { .. });
            if let Some((source, owner, project)) = source_run {
                if (project && !project_automatic) || (!project && !host_automatic) {
                    return Err(StoreError::DecisionNotAuthorized);
                }
                validate_automatic_answer(&transaction, &snapshot, answer, Some((source, owner)))?;
            } else if host_automatic {
                return Err(StoreError::DecisionNotAuthorized);
            }
            let verified_project = project_automatic && source_run.is_some();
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
                    super::validate_decision_seat(&transaction, snapshot.request.scope, seat)?;
                }
                (Actor::User, None) if snapshot.request.scope == DecisionScope::Host => {}
                (Actor::User | Actor::System, None) if current_holder == Actor::User => {}
                (Actor::System, None) if verified_project && matches!(current_holder, Actor::Seat(_)) => {}
                (Actor::System, Some(owner))
                    if current_holder == Actor::Seat(owner)
                        && matches!(answer.origin, AnswerOrigin::Automatic { delegating_authority } if delegating_authority == current_holder) =>
                {
                    super::validate_decision_seat(&transaction, snapshot.request.scope, owner)?;
                }
                _ => return Err(StoreError::DecisionNotAuthorized),
            }
            answer
                .validate_for(&snapshot.request, current_holder)
                .map_err(|source| StoreError::caused(StoreError::InvalidDecision, source))?;
            let resolves_block = snapshot.blocker_pin.is_some();
            let resumes_source_run = matches!(snapshot.source, Some(DecisionSource::ToolCall { .. }));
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
            let option = snapshot.request.response_options.iter()
                .find(|option| option.id == answer.selected_option)
                .ok_or(StoreError::InvalidDecision)?;
            save_snapshot(&transaction, &snapshot)?;
            super::append_decision_activity(
                &transaction, &snapshot, answer.actor,
                super::DecisionActivity::Answered { label: &option.label, reason: answer.note.as_deref() },
            )?;
            transaction.execute(
                "UPDATE decisions SET answer_command_json=?2 WHERE decision_id=?1",
                params![answer.decision.to_string(), serde_json::to_string(&input)?],
            )?;
            if answer.actor == Actor::User && answer.origin == hull_core::AnswerOrigin::Manual {
                let evidence_id = hull_core::EventId::new();
                let payload = serde_json::to_string(&answer.payload)?;
                crate::user_profile::record_decision_evidence(
                    &transaction,
                    hull_core::ProfileEvidenceSource::Answer(answer.decision),
                    evidence_id,
                    &format!("Question: {}\nChoice: {}\nAnswer: {}\nReason: {}",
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

                crate::work_activity::append_work_activity(
                    &transaction,
                    pin.task,
                    answer.actor,
                    crate::work_activity::WorkActivity::Unblocked,
                )?;
            }
            if let Some(wake) = input.continuation_wake {
                let (project, task, owner, source_run) = match scope {
                    DecisionScope::Host => {
                        let Some(DecisionSource::ToolCall { run, .. }) = snapshot.source else {
                            return Err(StoreError::InvalidDecision);
                        };
                        (None, None, snapshot.request.origin.requester, Some(run.to_string()))
                    }
                    DecisionScope::Project(scope) => {
                        let (task, owner) = if let Some(pin) = snapshot.blocker_pin {
                            (Some(pin.task), pin.owner)
                        } else {
                            (snapshot.request.origin.task, snapshot.request.origin.requester)
                        };
                        (Some(scope.project().to_string()), task.map(|id| id.to_string()), owner, snapshot.source.map(|source| source.run().to_string()))
                    }
                };
                transaction.execute(
                    "INSERT INTO wake_intents(id,project_id,task_id,target_seat,decision_id,source_run_id,state,continuation_context) VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",
                    params![wake.to_string(), project, task, owner.to_string(), answer.decision.to_string(), source_run, decision_answer_context(&snapshot, answer)?],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

fn validate_automatic_answer(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    answer: &hull_core::DecisionAnswer,
    host_run: Option<(DecisionSource, hull_core::SeatId)>,
) -> Result<(), StoreError> {
    let (source, owner) = host_run.ok_or(StoreError::DecisionNotAuthorized)?;
    let DecisionSource::ToolCall {
        run,
        attempt,
        assistant_message,
        call,
    } = source
    else {
        return Err(StoreError::DecisionNotAuthorized);
    };
    if call.as_uuid() != answer.command.as_uuid() {
        return Err(StoreError::DecisionNotAuthorized);
    }
    let record = crate::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &record, owner)?;
    if record.attempt != attempt {
        return Err(StoreError::DecisionNotAuthorized);
    }
    if snapshot.request.scope == DecisionScope::Host {
        if record.context.target != hull_core::RunTarget::Host
            || snapshot.source.is_some_and(|source| source.run() == run)
        {
            return Err(StoreError::DecisionNotAuthorized);
        }
        crate::seat_view::validate_seat_scope(transaction, None, owner)?;
    } else {
        super::validate_snapshot_scope(transaction, snapshot)?;
    }
    let message: Option<String> = transaction
        .query_row(
            "SELECT message_json FROM transcripts WHERE run_id=?1 AND attempt=?2 AND message_id=?3",
            params![
                run.to_string(),
                attempt.get(),
                assistant_message.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let message: hull_core::Message =
        serde_json::from_str(&message.ok_or(StoreError::DecisionNotAuthorized)?)?;
    if message.id() == assistant_message && message.role() == hull_core::Role::Assistant
        && message.content().iter().any(|block| {
            matches!(block, hull_core::ContentBlock::ToolCall(proposal) if proposal.id() == call && proposal.name() == "answer_decision" && answer_matches_call(proposal.arguments(), answer, snapshot))
        })
    {
        Ok(())
    } else {
        Err(StoreError::DecisionNotAuthorized)
    }
}

fn answer_matches_call(
    arguments: &serde_json::Value,
    answer: &hull_core::DecisionAnswer,
    snapshot: &DecisionSnapshot,
) -> bool {
    if arguments.as_object().is_none_or(|object| object.len() != 5)
        || arguments.get("project_id") != Some(&serde_json::json!(snapshot.request.scope.project()))
        || arguments
            .get("decision_id")
            .and_then(serde_json::Value::as_str)
            != Some(answer.decision.to_string().as_str())
        || arguments
            .get("option_id")
            .and_then(serde_json::Value::as_str)
            != Some(answer.selected_option.to_string().as_str())
        || arguments.get("basis").and_then(serde_json::Value::as_str) != answer.note.as_deref()
    {
        return false;
    }
    let value = arguments.get("answer").and_then(serde_json::Value::as_str);
    match &answer.payload {
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Text(text),
        }
        | hull_core::DecisionResponsePayload::ResolveBlock { answer: text } => {
            value == Some(text.as_str())
        }
        hull_core::DecisionResponsePayload::Reject { reason: Some(text) } => {
            value == Some(text.as_str())
        }
        hull_core::DecisionResponsePayload::Approve
        | hull_core::DecisionResponsePayload::Defer { until: None } => snapshot
            .request
            .response_options
            .iter()
            .find(|option| option.id == answer.selected_option)
            .is_some_and(|option| value == Some(option.label.as_str())),
        _ => false,
    }
}

fn acknowledge_answer_retry(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    input: &AnswerDecisionInput,
) -> Result<(), StoreError> {
    let stored: Option<String> = transaction
        .query_row(
            "SELECT answer_command_json FROM decisions WHERE project_id IS ?1 AND decision_id=?2",
            params![
                snapshot
                    .request
                    .scope
                    .project()
                    .map(|project| project.to_string()),
                input.answer.decision.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(stored) = stored else {
        return Err(StoreError::RevisionConflict);
    };
    let accepted: AnswerDecisionInput = serde_json::from_str(&stored)?;
    if accepted.answer.command != input.answer.command {
        return Err(StoreError::RevisionConflict);
    }
    if accepted == *input {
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
