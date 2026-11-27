use super::{AdvanceDecisionRouteInput, AnswerDecisionInput, insert_snapshot, latest_decision};
use crate::{Store, StoreError};
use hull_core::{
    Actor, AnswerOrigin, DecisionHopState, DecisionQuestionKind, DecisionRevision, DecisionScope,
    DecisionSnapshot, DecisionSource, DecisionState, RunState, Scope, Timestamp,
};
use rusqlite::{TransactionBehavior, params};

#[derive(Clone, Copy)]
enum AutomaticAnswerTarget {
    Host,
    Project,
}

impl Store {
    /// Atomically interrupts an active generation, records its typed stop reason, and creates the
    /// corresponding user-routed inbox decision.
    ///
    /// # Errors
    ///
    /// Returns an error for stale ownership, invalid decision data,
    /// or persistence failure.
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
            let run = crate::load_run(&transaction, input.run)?;
            let context = &run.context;
            let project = context
                .project()
                .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))?;
            let request = &input.decision;
            if request.state != DecisionState::Open
                || request.revision != DecisionRevision::FIRST
                || request.current_hop != Some(0)
                || request.route.len() != 1
                || request.route.first().is_none_or(|hop| {
                    hop.state != DecisionHopState::Current || hop.holder != Actor::User
                })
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
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            let decision_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE decision_id=?1)",
                [request.id.to_string()],
                |row| row.get(0),
            )?;
            if decision_exists {
                return Err(StoreError::Decision(
                    crate::DecisionErrorKind::AlreadyExists,
                ));
            }
            request
                .validate()
                .map_err(|_| StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            crate::validate_seat_membership(&transaction, project, input.owner)?;
            crate::runs::validate_live_run(&transaction, &run, input.owner)?;
            if run.attempt != input.attempt {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }

            if request.scope != DecisionScope::Project(Scope::of_project(project)) {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            crate::validate_scope_parents(&transaction, &Scope::of_project(project))?;

            crate::runs::end_run(&transaction, context, RunState::Interrupted, None)?;
            let snapshot = DecisionSnapshot {
                request: input.decision,
                blocker_pin: None,
                source: Some(DecisionSource::Run {
                    run: input.run,
                    attempt: input.attempt,
                }),
                away_triage: None,
                ambiguous_triage_messages: Vec::new(),
            };
            insert_snapshot(&transaction, &snapshot)?;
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
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            if request.revision != input.expected_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let current_hop = request.current_hop.ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            let current = usize::try_from(current_hop).map_err(|_| StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            let current_route_hop = request
                .route
                .get(current)
                .ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            let current_holder = current_route_hop.holder;
            let next = current.checked_add(1).ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            let next_hop = *request
                .route
                .get(next)
                .ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))?;
            let is_override = input.actor == Actor::User && current_holder != Actor::User;
            if input.actor == current_holder {
                match (input.actor, input.owner) {
                    (Actor::Seat(seat), Some(owner)) if seat == owner => {
                        super::validate_decision_seat(&transaction, request.scope, seat)?;
                    }
                    (Actor::User, None) => {}
                    _ => return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized)),
                }
                if input.user_override_reason.is_some() {
                    return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload));
                }
            } else if is_override {
                if input.owner.is_some()
                    || input
                        .user_override_reason
                        .as_deref()
                        .is_none_or(|reason| reason.trim().is_empty())
                {
                    return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized));
                }
            } else {
                return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized));
            }
            if next_hop.state != DecisionHopState::Waiting {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            let next_revision = request.revision.next().ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
            request.route[current].state = DecisionHopState::Superseded;
            request.route[next].state = DecisionHopState::Current;
            request.route[next].entered_at = Timestamp::now();
            request.current_hop = Some(
                u32::try_from(next)
                    .map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?,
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
            let decision = input.decision.to_string();
            transaction.execute(
                "UPDATE decisions SET revision=?2, route_json=?3, current_hop=?4,
                 current_holder_json=?5 WHERE decision_id=?1",
                params![
                    decision,
                    i64::try_from(next_revision.get()).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                    serde_json::to_string(&snapshot.request.route)?,
                    snapshot.request.current_hop,
                    serde_json::to_string(&next_hop.holder)?,
                ],
            )?;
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
                    params![decision, activity_id, reason],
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

    /// Answers a Host decision from a live tool invocation, atomically checking its authority.
    ///
    /// # Errors
    /// Returns an error when the run, answer, or Away policy is no longer valid.
    pub fn answer_decision_from_host_run(
        &self,
        input: AnswerDecisionInput,
        source: DecisionSource,
        owner: hull_core::SeatId,
    ) -> Result<(), StoreError> {
        self.answer_decision_inner(input, Some((source, owner, AutomaticAnswerTarget::Host)))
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
        self.answer_decision_inner(input, Some((source, owner, AutomaticAnswerTarget::Project)))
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
        source_run: Option<(DecisionSource, hull_core::SeatId, AutomaticAnswerTarget)>,
    ) -> Result<(), StoreError> {
        let answer = &input.answer;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let decision = answer.decision.to_string();
            let (mut snapshot, stored_answer) = {
                let mut statement = transaction.prepare("SELECT * FROM decisions WHERE decision_id=?1")?;
                let mut rows = statement.query([&decision])?;
                let row = rows.next()?.ok_or(StoreError::Decision(crate::DecisionErrorKind::NotFound))?;
                let snapshot = super::read_decision_snapshot(row)?;
                let stored_answer: Option<String> = row.get("answer_command_json")?;
                (snapshot, stored_answer)
            };
            match (answer.origin, snapshot.request.scope, source_run) {
                (AnswerOrigin::Automatic { .. }, DecisionScope::Host, Some((source, owner, AutomaticAnswerTarget::Host)))
                | (AnswerOrigin::Automatic { .. }, DecisionScope::Project(_), Some((source, owner, AutomaticAnswerTarget::Project))) => {
                    super::answer_authority::validate_automatic_answer(&transaction, &snapshot, &input, (source, owner))?;
                }
                (_, _, Some(_)) | (AnswerOrigin::Automatic { .. }, DecisionScope::Host, None) => {
                    return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized));
                }
                (_, _, None) => {}
            }
            let verified_run = source_run.is_some();
            if snapshot.request.state != DecisionState::Open {
                return acknowledge_answer_retry(stored_answer.as_deref(), &input);
            }
            match answer.origin {
                AnswerOrigin::Automatic { .. } => {
                    let (policy, _) = crate::away::load_presence(&transaction, None)?;
                    if policy.mode != hull_core::PresenceMode::Away {
                        return Err(StoreError::Command(crate::CommandErrorKind::Conflict("automatic decision answers require the user to be away")));
                    }
                }
                AnswerOrigin::Manual => {}
            }
            let current_holder = snapshot
                .request
                .current_holder()
                .ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            match (answer.actor, input.owner) {
                (Actor::Seat(seat), Some(owner)) if current_holder == Actor::Seat(seat) && owner == seat => {
                    super::validate_decision_seat(&transaction, snapshot.request.scope, seat)?;
                }
                (Actor::User, None) if snapshot.request.scope == DecisionScope::Host => {}
                (Actor::User | Actor::System, None) if current_holder == Actor::User => {}
                (Actor::System, None) if verified_run && matches!(current_holder, Actor::Seat(_)) => {}
                (Actor::System, Some(owner))
                    if current_holder == Actor::Seat(owner)
                        && matches!(answer.origin, AnswerOrigin::Automatic { delegating_authority } if delegating_authority == current_holder) =>
                {
                    super::validate_decision_seat(&transaction, snapshot.request.scope, owner)?;
                }
                _ => return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized)),
            }
            answer
                .validate_for(&snapshot.request, current_holder)
                .map_err(|source| StoreError::caused(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload), source))?;
            let resolves_block = snapshot.blocker_pin.is_some();
            let resumes_source_run = matches!(snapshot.source, Some(DecisionSource::ToolCall { .. }));
            let needs_continuation_wake = resolves_block || resumes_source_run;
            if needs_continuation_wake != input.continuation_wake.is_some() {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload));
            }
            if let Some(pin) = snapshot.blocker_pin {
                let changed = transaction.execute(
                    "UPDATE tasks SET blocked_reason=NULL
                     WHERE id=?1 AND state='pending' AND blocked_reason IS NOT NULL AND owner=?2",
                    params![pin.task.to_string(), pin.owner.to_string()],
                )?;
                if changed != 1 {
                    return Err(StoreError::Decision(crate::DecisionErrorKind::BlockerChanged));
                }
            }
            let next_revision = snapshot
                .request
                .revision
                .next()
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
            if let Some(hull_core::AwayTriage::Claimed { message, message_fingerprint, .. }) = snapshot.away_triage {
                crate::pending_messages::remove_claimed_triage(
                    &transaction, self.hull_seat_id(), message, message_fingerprint,
                )?;
            }
            for hop in &mut snapshot.request.route {
                if hop.state == DecisionHopState::Current {
                    hop.state = DecisionHopState::Answered;
                } else if hop.state == DecisionHopState::Waiting {
                    hop.state = DecisionHopState::Superseded;
                }
            }
            let scope = snapshot.request.scope;
            let option = snapshot.request.response_options.iter()
                .find(|option| option.id == answer.selected_option)
                .ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            transaction.execute(
                "UPDATE decisions SET state='answered', current_hop=NULL, current_holder_json='null',
                 revision=?2, route_json=?3, answer_command_json=?4 WHERE decision_id=?1",
                params![
                    decision,
                    i64::try_from(next_revision.get()).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                    serde_json::to_string(&snapshot.request.route)?,
                    serde_json::to_string(&input)?,
                ],
            )?;
            super::append_decision_activity(
                &transaction, &snapshot, answer.actor,
                super::DecisionActivity::Answered { label: &option.label, reason: answer.note.as_deref() },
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
            if let Some(pin) = snapshot.blocker_pin {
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
                            return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload));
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
                let context = serde_json::to_string(&serde_json::json!({
                    "question": &snapshot.request.question,
                    "selected_option": &option.label,
                    "response": &answer.payload,
                    "note": &answer.note,
                })).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?;
                transaction.execute(
                    "INSERT INTO wake_intents(id,project_id,task_id,target_seat,decision_id,source_run_id,state,continuation_context) VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",
                    params![wake.to_string(), project, task, owner.to_string(), decision, source_run, context],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

fn acknowledge_answer_retry(
    stored_answer: Option<&str>,
    input: &AnswerDecisionInput,
) -> Result<(), StoreError> {
    let stored_answer = stored_answer.ok_or(StoreError::Command(
        crate::CommandErrorKind::RevisionConflict,
    ))?;
    let accepted: AnswerDecisionInput = serde_json::from_str(stored_answer)?;
    if accepted.answer.command != input.answer.command {
        return Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict,
        ));
    }
    if accepted == *input {
        Ok(())
    } else {
        Err(StoreError::Command(
            crate::CommandErrorKind::PayloadConflict,
        ))
    }
}
