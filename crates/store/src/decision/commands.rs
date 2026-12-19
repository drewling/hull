use super::{AnswerDecisionInput, insert_snapshot};
use crate::{Store, StoreError};
use hull_core::{
    Actor, AnswerOrigin, DecisionQuestionKind, DecisionRevision, DecisionScope, DecisionSnapshot,
    DecisionSource, DecisionState, RunState, Scope,
};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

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
    ) -> Result<Vec<crate::PendingMessage>, StoreError> {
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

            let released =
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
            Ok(released)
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

    /// Withdraws an open question on behalf of the seat that asked it. No wake is queued. Returns
    /// the run and task that asked when nothing else is left to continue that task.
    ///
    /// # Errors
    /// Returns an error when the decision is missing, answered, withdrawn already, asked by
    /// another seat, or outside the run's scope.
    pub fn withdraw_decision(
        &self,
        decision: hull_core::DecisionId,
        owner: hull_core::SeatId,
        project: Option<hull_core::ProjectId>,
        reason: &str,
    ) -> Result<Option<(hull_core::RunId, hull_core::TaskId)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let snapshot = {
                let mut statement =
                    transaction.prepare("SELECT * FROM decisions WHERE decision_id=?1")?;
                let mut rows = statement.query([decision.to_string()])?;
                let row = rows
                    .next()?
                    .ok_or(StoreError::Decision(crate::DecisionErrorKind::NotFound))?;
                super::read_decision_snapshot(row)?
            };
            let request = &snapshot.request;
            if request.scope.project() != project || request.origin.requester != owner {
                return Err(StoreError::Decision(
                    crate::DecisionErrorKind::NotAuthorized,
                ));
            }
            if request.state != DecisionState::Open {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            let next_revision = request
                .revision
                .next()
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
            if let Some(hull_core::AwayTriage::Claimed {
                message,
                message_fingerprint,
                ..
            }) = snapshot.away_triage
            {
                crate::pending_messages::remove_claimed_triage(
                    &transaction,
                    self.hull_seat_id(),
                    message,
                    message_fingerprint,
                )?;
            }
            transaction.execute(
                "UPDATE decisions SET state='cancelled', revision=?2 WHERE decision_id=?1",
                params![
                    decision.to_string(),
                    i64::try_from(next_revision.get())
                        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                ],
            )?;
            super::append_decision_activity(
                &transaction,
                &snapshot,
                Actor::Seat(owner),
                super::DecisionActivity::Withdrawn { reason },
            )?;
            if let Some(pin) = snapshot.blocker_pin {
                let changed = transaction.execute(
                    "UPDATE tasks SET blocked_reason=NULL
                     WHERE id=?1 AND state='pending' AND blocked_reason IS NOT NULL AND owner=?2",
                    params![pin.task.to_string(), pin.owner.to_string()],
                )?;
                if changed == 1 {
                    crate::work_activity::append_work_activity(
                        &transaction,
                        pin.task,
                        Actor::Seat(owner),
                        crate::work_activity::WorkActivity::Unblocked,
                    )?;
                }
            }
            let asked: Option<(String, String)> = transaction
                .query_row(
                    "SELECT asked.id,asked.task_id FROM decisions
                     JOIN runs asked ON asked.id=source_run_id
                     WHERE decision_id=?1 AND asked.task_id IS NOT NULL
                         AND NOT EXISTS(SELECT 1 FROM runs
                             LEFT JOIN decisions other ON other.source_run_id=runs.id AND other.state='open'
                             WHERE runs.task_id=asked.task_id
                                 AND (runs.state='running' OR other.decision_id IS NOT NULL))
                         AND NOT EXISTS(SELECT 1 FROM wake_intents
                             WHERE task_id=asked.task_id AND state='pending' AND stop_reason IS NULL)
                         AND NOT EXISTS(SELECT 1 FROM pending_messages
                             WHERE task_id=asked.task_id AND claimed_run IS NULL)",
                    [decision.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let asked = asked
                .map(|(run, task)| Ok::<_, StoreError>((crate::parse_id(&run)?, crate::parse_id(&task)?)))
                .transpose()?;
            if let Some((_, task)) = asked {
                crate::runs::close_ended_task(&transaction, task)?;
            }
            transaction.commit()?;
            Ok(asked)
        })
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
            let (snapshot, stored_answer) = {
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
            if !matches!(answer.actor, Actor::User | Actor::System) || input.owner.is_some() {
                return Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized));
            }
            answer
                .validate_for(&snapshot.request)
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
            let scope = snapshot.request.scope;
            let option = snapshot.request.response_options.iter()
                .find(|option| option.id == answer.selected_option)
                .ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload))?;
            transaction.execute(
                "UPDATE decisions SET state='answered', revision=?2, answer_command_json=?3 WHERE decision_id=?1",
                params![
                    decision,
                    i64::try_from(next_revision.get()).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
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
                    "source": match answer.origin {
                        hull_core::AnswerOrigin::Manual => "manual",
                        hull_core::AnswerOrigin::Automatic { .. } => "away",
                    },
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
