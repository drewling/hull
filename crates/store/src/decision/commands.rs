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
}

#[derive(Clone, Copy)]
enum AutomaticAnswerTarget {
    Host,
    Project,
}

/// Host-authorized scope and the exact version displayed before a client answered.
#[derive(Clone, Copy)]
pub struct QuestionPin {
    pub project: hull_core::ProjectId,
    pub revision: hull_core::DecisionRevision,
    pub origin: hull_core::DecisionOrigin,
    pub blocker: Option<hull_core::DecisionBlockerPin>,
}

impl QuestionPin {
    fn check(
        self,
        snapshot: &DecisionSnapshot,
        answer: &hull_core::DecisionAnswer,
    ) -> Result<(), StoreError> {
        use hull_core::{DecisionResponsePayload, DecisionValue};
        let request = &snapshot.request;
        if request.scope.project() != Some(self.project)
            || answer.origin != AnswerOrigin::Manual
            || request.proposal.is_some()
            || !request.review_links.is_empty()
            || !request.evidence.is_empty()
        {
            return Err(StoreError::Decision(
                crate::DecisionErrorKind::NotAuthorized,
            ));
        }
        // A committed answer advances the revision once. Only the original command and
        // payload can then pass acknowledge_answer_retry, never a new submission.
        let expected = match request.state {
            DecisionState::Open => Some(self.revision),
            DecisionState::Answered => self.revision.next(),
            DecisionState::Cancelled => None,
        };
        if expected != Some(request.revision) || request.origin != self.origin {
            return Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict,
            ));
        }
        if snapshot.blocker_pin != self.blocker
            || (self.blocker.is_some() && snapshot.source.is_none())
        {
            return Err(StoreError::Decision(
                crate::DecisionErrorKind::BlockerChanged,
            ));
        }
        match &answer.payload {
            DecisionResponsePayload::Choose {
                value: DecisionValue::Text(text),
            } if request
                .response_options
                .iter()
                .any(|choice| choice.id == answer.selected_option && choice.label == *text) =>
            {
                Ok(())
            }
            DecisionResponsePayload::ResolveBlock { answer }
                if !answer.trim().is_empty() && self.blocker.is_some() =>
            {
                Ok(())
            }
            _ => Err(StoreError::Decision(
                crate::DecisionErrorKind::InvalidPayload,
            )),
        }
    }
}

impl Store {
    /// Answer the project question only if its displayed revision and blocker still match.
    ///
    /// # Errors
    /// Rejects stale, out-of-scope or unsupported answers before any mutation.
    pub fn answer_pinned_question(
        &self,
        pin: QuestionPin,
        input: AnswerDecisionInput,
    ) -> Result<(), StoreError> {
        self.answer_decision_inner(input, Some(pin), None)
    }

    /// Records a decision answer and, for `ResolveBlock`, atomically unblocks and saves the answer for the asking seat.
    ///
    /// # Errors
    ///
    /// Returns an error for stale state, unauthorized actors, invalid answers, or a changed blocker pin.
    // Keep answer, blocker update, saved message, and activity in one transaction boundary.
    pub fn answer_decision(&self, input: AnswerDecisionInput) -> Result<(), StoreError> {
        self.answer_decision_inner(input, None, None)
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
        self.answer_decision_inner(
            input,
            None,
            Some((source, owner, AutomaticAnswerTarget::Host)),
        )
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
        self.answer_decision_inner(
            input,
            None,
            Some((source, owner, AutomaticAnswerTarget::Project)),
        )
    }

    /// Withdraws an open question on behalf of the seat that asked it. Nothing is queued for the seat.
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
            self.withdraw_settling(&transaction, &snapshot, Actor::Seat(owner), reason)?;
            transaction.commit()?;
            Ok(WithdrawnQuestion { decision, project })
        })
    }

    /// Withdraws one open question and ends the task that asked it when nothing else is left to
    /// continue it. No later turn answers a request that stopped on the question, so why it went
    /// away is its answer.
    fn withdraw_settling(
        &self,
        transaction: &Transaction<'_>,
        snapshot: &DecisionSnapshot,
        actor: Actor,
        reason: &str,
    ) -> Result<(), StoreError> {
        self.withdraw_in(transaction, snapshot, actor, reason)?;
        let asked: Option<String> = transaction
            .query_row(
                "SELECT asked.task_id FROM decisions JOIN runs asked ON asked.id=source_run_id
                 WHERE decision_id=?1",
                [snapshot.request.id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let Some(task) = asked else {
            return Ok(());
        };
        transaction.execute(
            concat!(
                "UPDATE tasks SET status='answered',reply=?2
                 WHERE id=?1 AND status='waiting' AND NOT ",
                crate::requests::held!("tasks.id")
            ),
            params![
                task,
                format!("I withdrew the question this work was waiting on: {reason}")
            ],
        )?;
        crate::runs::close_ended_task(transaction, crate::parse_id(&task)?)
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
                self.withdraw_settling(transaction, &question, actor, &reason)?;
                Ok(WithdrawnQuestion {
                    decision: question.request.id,
                    project: question.request.scope.project(),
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
        if let Some(hull_core::AwayTriage::Claimed { message }) = snapshot.away_triage {
            crate::pending_messages::remove_claimed_triage(
                transaction,
                self.hull_seat_id(),
                message,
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
            let changed = clear_blocker(transaction, snapshot, pin)?;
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
        reason = "Answer authorization, decision state, activity, and the saved message must settle in one transaction."
    )]
    fn answer_decision_inner(
        &self,
        input: AnswerDecisionInput,
        expected: Option<QuestionPin>,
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
            if let Some(pin) = expected {
                pin.check(&snapshot, answer)?;
            }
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
            if let Some(pin) = snapshot.blocker_pin {
                let changed = clear_blocker(&transaction, &snapshot, &pin)?;
                if changed != 1 {
                    return Err(StoreError::Decision(crate::DecisionErrorKind::BlockerChanged));
                }
            }
            let next_revision = snapshot
                .request
                .revision
                .next()
                .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
            if let Some(hull_core::AwayTriage::Claimed { message }) = snapshot.away_triage {
                crate::pending_messages::remove_claimed_triage(
                    &transaction, self.hull_seat_id(), message,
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
            if resolves_block || resumes_source_run {
                let (task, owner, source_run, chat) = match scope {
                    DecisionScope::Host => {
                        let Some(DecisionSource::ToolCall { run, .. }) = snapshot.source else {
                            return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidPayload));
                        };
                        (None, snapshot.request.origin.requester, Some(run.to_string()), true)
                    }
                    DecisionScope::Project(_) => {
                        let (task, owner) = if let Some(pin) = snapshot.blocker_pin {
                            (Some(pin.task), pin.owner)
                        } else {
                            (snapshot.request.origin.task, snapshot.request.origin.requester)
                        };
                        let source_run = snapshot.source.map(|source| source.run());
                        // A chat question has no task of its own to go on with.
                        let chat = task.is_none();
                        let task = match (task, source_run) {
                            (Some(task), _) => Some(task.to_string()),
                            (None, Some(run)) => crate::runs::load_run(&transaction, run)?
                                .context
                                .task()
                                .map(|task| task.to_string()),
                            (None, None) => None,
                        };
                        (task, owner, source_run.map(|run| run.to_string()), chat)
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
                let source_stopped: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1 AND state IN ('cancelled','interrupted'))",
                    [&source_run],
                    |row| row.get(0),
                )?;
                // A task goes on after its asking turn stopped; a Hull chat turn does not.
                let task = task.as_deref().map(crate::parse_id).transpose()?;
                if source_stopped && chat {
                    transaction.execute(
                        "UPDATE decisions SET continuation_stop='source_interrupted' WHERE decision_id=?1",
                        [&decision],
                    )?;
                } else {
                    crate::pending_messages::insert_continuation(
                        &transaction,
                        (hull_core::MessageId::new(), owner, task),
                        &context,
                        (source_run.as_deref().map(crate::parse_id).transpose()?, Some(&decision)),
                    )?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

// A run-bound question installs its own blocker. A later block by the same owner
// must survive an answer or withdrawal. Local standalone decisions predate that pin.
fn clear_blocker(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    pin: &hull_core::DecisionBlockerPin,
) -> Result<usize, StoreError> {
    let reason = snapshot
        .source
        .map(|_| super::waiting_reason(snapshot.request.id));
    Ok(transaction.execute(
        "UPDATE tasks SET blocked_reason=NULL
         WHERE id=?1 AND state='pending' AND owner=?2 AND blocked_reason IS NOT NULL
         AND (?3 IS NULL OR blocked_reason=?3)",
        params![pin.task.to_string(), pin.owner.to_string(), reason],
    )?)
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
