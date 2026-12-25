use super::AnswerDecisionInput;
use crate::{Store, StoreError};
use hull_core::{
    Actor, AnswerOrigin, DecisionScope, DecisionSnapshot, DecisionSource, DecisionState,
};
use rusqlite::{OptionalExtension as _, Transaction, TransactionBehavior, params};

/// An open question withdrawn because what it was about is gone.
#[derive(Clone, Copy, Debug)]
pub struct WithdrawnQuestion {
    pub decision: hull_core::DecisionId,
    /// `None` for a Hull chat question.
    pub project: Option<hull_core::ProjectId>,
    pub requester: hull_core::SeatId,
    /// The run and task that asked, when nothing else is left to continue that task.
    pub asked: Option<(hull_core::RunId, hull_core::TaskId)>,
}

#[derive(Clone, Copy)]
enum AutomaticAnswerTarget {
    Host,
    Project,
}

impl Store {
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

    /// Withdraws an open question on behalf of the seat that asked it. No wake is queued.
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
    ) -> Result<WithdrawnQuestion, StoreError> {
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
            let asked =
                self.withdraw_settling(&transaction, &snapshot, Actor::Seat(owner), reason)?;
            transaction.commit()?;
            Ok(WithdrawnQuestion {
                decision,
                project,
                requester: owner,
                asked,
            })
        })
    }

    /// Withdraws one open question and ends the task that asked it when nothing else is left to
    /// continue it, returning that task and its run so whoever asked for the work can be told.
    fn withdraw_settling(
        &self,
        transaction: &Transaction<'_>,
        snapshot: &DecisionSnapshot,
        actor: Actor,
        reason: &str,
    ) -> Result<Option<(hull_core::RunId, hull_core::TaskId)>, StoreError> {
        self.withdraw_in(transaction, snapshot, actor, reason)?;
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
                [snapshot.request.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let asked = asked
            .map(|(run, task)| {
                Ok::<_, StoreError>((crate::parse_id(&run)?, crate::parse_id(&task)?))
            })
            .transpose()?;
        if let Some((_, task)) = asked {
            crate::runs::close_ended_task(transaction, task)?;
        }
        Ok(asked)
    }

    /// Withdraws every open question that only mattered while `seat` was on the team, whoever
    /// asked it.
    pub(crate) fn withdraw_about_seat(
        &self,
        transaction: &Transaction<'_>,
        seat: hull_core::SeatId,
        actor: Actor,
    ) -> Result<Vec<WithdrawnQuestion>, StoreError> {
        let questions = decision_snapshots(
            transaction,
            "SELECT * FROM decisions WHERE about_seat_id=?1 AND state='open'",
            &seat.to_string(),
        )?;
        if questions.is_empty() {
            return Ok(Vec::new());
        }
        let name: String = transaction.query_row(
            "SELECT name FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )?;
        let reason = format!("{name} was removed.");
        questions
            .into_iter()
            .map(|question| {
                Ok(WithdrawnQuestion {
                    decision: question.request.id,
                    project: question.request.scope.project(),
                    requester: question.request.origin.requester,
                    asked: self.withdraw_settling(transaction, &question, actor, &reason)?,
                })
            })
            .collect()
    }

    /// Withdraws Hull chat's open questions about a project's seats, which would otherwise
    /// outlive the deleted project. Hull chat has no tasks, so nobody is waiting on them.
    pub(crate) fn withdraw_about_project(
        &self,
        transaction: &Transaction<'_>,
        project: hull_core::ProjectId,
    ) -> Result<(), StoreError> {
        let questions = decision_snapshots(
            transaction,
            "SELECT * FROM decisions WHERE state='open' AND project_id IS NULL
                 AND about_seat_id IN (SELECT id FROM seats WHERE project_id=?1)",
            &project.to_string(),
        )?;
        for question in &questions {
            self.withdraw_in(
                transaction,
                question,
                Actor::User,
                "Its project was deleted.",
            )?;
        }
        Ok(())
    }

    /// Cancels one open question and frees the task it blocked.
    pub(crate) fn withdraw_in(
        &self,
        transaction: &Transaction<'_>,
        snapshot: &DecisionSnapshot,
        actor: Actor,
        reason: &str,
    ) -> Result<(), StoreError> {
        let request = &snapshot.request;
        let next_revision = request
            .revision
            .next()
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        if let Some(hull_core::AwayTriage::Claimed {
            message,
            message_fingerprint,
            ..
        }) = &snapshot.away_triage
        {
            crate::pending_messages::remove_claimed_triage(
                transaction,
                self.hull_seat_id(),
                *message,
                *message_fingerprint,
            )?;
        }
        transaction.execute(
            "UPDATE decisions SET state='cancelled', revision=?2 WHERE decision_id=?1",
            params![
                request.id.to_string(),
                i64::try_from(next_revision.get())
                    .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
            ],
        )?;
        super::append_decision_activity(
            transaction,
            snapshot,
            actor,
            super::DecisionActivity::Withdrawn { reason },
        )?;
        if let Some(pin) = &snapshot.blocker_pin {
            let changed = transaction.execute(
                "UPDATE tasks SET blocked_reason=NULL
                 WHERE id=?1 AND state='pending' AND blocked_reason IS NOT NULL AND owner=?2",
                params![pin.task.to_string(), pin.owner.to_string()],
            )?;
            if changed == 1 {
                crate::work_activity::append_work_activity(
                    transaction,
                    pin.task,
                    actor,
                    crate::work_activity::WorkActivity::Unblocked,
                )?;
            }
        }
        Ok(())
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
            let option_label = snapshot.request.response_options.iter()
                .find(|option| option.id == answer.selected_option)
                .map(|option| option.label.as_str())
                .or(match (&answer.payload, snapshot.request.is_open_question()) {
                    (hull_core::DecisionResponsePayload::Choose { value: hull_core::DecisionValue::Text(text) }, true) => Some(text.as_str()),
                    _ => None,
                })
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
                super::DecisionActivity::Answered { label: option_label, reason: answer.note.as_deref() },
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
                        crate::user_profile::bounded_evidence_field(option_label, 256),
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
                    "selected_option": option_label,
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

fn decision_snapshots(
    transaction: &Transaction<'_>,
    sql: &str,
    id: &str,
) -> Result<Vec<DecisionSnapshot>, StoreError> {
    let mut statement = transaction.prepare(sql)?;
    let mut rows = statement.query([id])?;
    let mut snapshots = Vec::new();
    while let Some(row) = rows.next()? {
        snapshots.push(super::read_decision_snapshot(row)?);
    }
    Ok(snapshots)
}
