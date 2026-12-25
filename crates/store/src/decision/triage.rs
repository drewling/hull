use super::latest_decision;
use crate::{PendingMessage, Store, StoreError};
use hull_core::{
    AwayTriage, ContentBlock, DecisionId, DecisionRevision, DecisionSource, DecisionState, Message,
    MessageId, PresenceMode, ProjectId, Role,
};
use rusqlite::{Transaction, TransactionBehavior, params};

/// One proposed Hull message, committed only with its decision's triage claim.
#[derive(Clone, Debug)]
pub struct AwayTriageClaim {
    pub project: Option<ProjectId>,
    pub decision: DecisionId,
    pub message: PendingMessage,
    pub expected_revision: DecisionRevision,
}

impl AwayTriageClaim {
    fn persist(
        &self,
        transaction: &Transaction<'_>,
        hull: hull_core::SeatId,
    ) -> Result<MessageId, StoreError> {
        if self.message.seat != hull
            || self.message.from_seat != hull
            || self.message.work.is_some()
            || self.message.text.trim().is_empty()
        {
            return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
        }
        let collision: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_messages WHERE id=?1) OR EXISTS(SELECT 1 FROM transcripts WHERE message_id=?1)",
            [self.message.id.to_string()], |row| row.get(0),
        )?;
        if collision {
            return Err(StoreError::Command(
                crate::CommandErrorKind::PayloadConflict,
            ));
        }
        crate::pending_messages::insert_pending_in_transaction(transaction, &self.message, None)?;
        let claimed = AwayTriage::Claimed {
            message: self.message.id,
            message_fingerprint: crate::pending_messages::triage_message_fingerprint(
                &self.message,
            )?,
        };
        transaction.execute(
            "UPDATE decisions SET away_triage_json=?2 WHERE decision_id=?1",
            params![self.decision.to_string(), serde_json::to_string(&claimed)?],
        )?;
        Ok(self.message.id)
    }
}

impl Store {
    /// Marks a new question eligible after its original post-tool hook has completed.
    ///
    /// Only a still-live source with its exact successful result can be marked ready.
    /// A claimed or settled decision is a no-op; startup never calls this operation.
    ///
    /// # Errors
    /// Returns an error when the decision cannot be read or the source does not match.
    pub fn complete_away_triage_hook(
        &self,
        project: Option<ProjectId>,
        decision: DecisionId,
        source: DecisionSource,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let snapshot = latest_decision(&transaction, decision)?;
            if snapshot.request.scope.project() != project {
                return Err(StoreError::Decision(crate::DecisionErrorKind::NotFound));
            }
            let DecisionSource::ToolCall {
                run, attempt, call, ..
            } = source
            else {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            };
            if snapshot.source != Some(source) {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            if snapshot.request.state != DecisionState::Open || snapshot.away_triage.is_some() {
                transaction.commit()?;
                return Ok(false);
            }
            let record = crate::load_run(&transaction, run)?;
            crate::runs::validate_live_run(&transaction, &record, snapshot.request.origin.requester)?;
            if record.attempt != attempt {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            let (total, succeeded) = {
                let mut statement = transaction.prepare(
                    "SELECT message_json FROM transcripts WHERE run_id=?1 AND attempt=?2 ORDER BY sequence",
                )?;
                let mut rows = statement.query(params![run.to_string(), attempt.get()])?;
                let mut total = 0_u64;
                let mut succeeded = 0_u64;
                while let Some(row) = rows.next()? {
                    let message: Message = serde_json::from_str(&row.get::<_, String>(0)?)?;
                    if message.role() == Role::Tool {
                        for block in message.content() {
                            if let ContentBlock::ToolResult(result) = block && result.call_id() == call {
                                total = total.saturating_add(1);
                                if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }) {
                                    succeeded = succeeded.saturating_add(1);
                                }
                            }
                        }
                    }
                }
                (total, succeeded)
            };
            if total != 1 || succeeded != 1 {
                return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
            }
            transaction.execute(
                "UPDATE decisions SET away_triage_json=?2 WHERE decision_id=?1",
                params![decision.to_string(), serde_json::to_string(&AwayTriage::Ready)?],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    /// Atomically claims a decision for Hull and stores the matching pending message.
    ///
    /// Claims require Away and ready state, so a claimed question is never claimed again.
    ///
    /// # Errors
    /// Returns an error for identity collisions or I/O.
    pub fn claim_away_triage(
        &self,
        input: AwayTriageClaim,
    ) -> Result<Option<MessageId>, StoreError> {
        let hull = self.hull_seat_id();
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let snapshot = latest_decision(&transaction, input.decision)?;
            if snapshot.request.scope.project() != input.project {
                return Err(StoreError::Decision(crate::DecisionErrorKind::NotFound));
            }
            let (policy, _) = crate::away::load_presence(&transaction, None)?;
            let active_project = if let Some(project) = input.project {
                transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                    [project.to_string()],
                    |row| row.get(0),
                )?
            } else {
                true
            };
            let claimed = if !active_project
                || policy.mode != PresenceMode::Away
                || snapshot.request.revision != input.expected_revision
                || snapshot.request.state != DecisionState::Open
                || snapshot.away_triage != Some(AwayTriage::Ready)
                || super::triage_status::pending_away_triage(&transaction, hull)?.is_some()
            {
                None
            } else {
                Some(input.persist(&transaction, hull)?)
            };
            transaction.commit()?;
            Ok(claimed)
        })
    }
}
