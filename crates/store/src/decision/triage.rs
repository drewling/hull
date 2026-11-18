use super::{latest_decision, save_snapshot};
use crate::{PendingMessage, Store, StoreError};
use hull_core::{
    Actor, AwayTriage, AwayTriageExpectation, AwayTriageRetry, ContentBlock, DecisionId,
    DecisionRevision, DecisionSource, DecisionState, Message, MessageId, PresenceMode, ProjectId,
    Role,
};
use rusqlite::{Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

/// Identifies either an automatic Away claim or an explicit local-user retry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwayTriageClaimMode {
    Automatic {
        expected_revision: DecisionRevision,
    },
    Retry {
        actor: Actor,
        retry: AwayTriageRetry,
    },
}

/// One proposed Hull message, committed only with its decision's triage claim.
#[derive(Clone, Debug)]
pub struct AwayTriageClaim {
    pub project: Option<ProjectId>,
    pub decision: DecisionId,
    pub message: PendingMessage,
    pub mode: AwayTriageClaimMode,
}

impl AwayTriageClaim {
    fn payload_hash(&self) -> Result<[u8; 32], StoreError> {
        Ok(Sha256::digest(serde_json::to_vec(&(
            self.message.seat,
            self.message.work,
            self.message.from_seat,
            &self.message.text,
            &self.message.display_text,
        ))?)
        .into())
    }

    fn persist(
        &self,
        transaction: &Transaction<'_>,
        snapshot: &mut hull_core::DecisionSnapshot,
        hull: hull_core::SeatId,
    ) -> Result<MessageId, StoreError> {
        let retry = match self.mode {
            AwayTriageClaimMode::Retry { retry, .. } => Some(retry),
            AwayTriageClaimMode::Automatic { .. } => None,
        };
        let (earlier_attempts, unattributed_history) = if retry.is_some() {
            prior_attempt(snapshot)?
        } else {
            (0, false)
        };
        if self.message.seat != hull
            || self.message.from_seat != hull
            || self.message.work.is_some()
            || self.message.text.trim().is_empty()
        {
            return Err(StoreError::InvalidTransition);
        }
        let collision: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_messages WHERE id=?1) OR EXISTS(SELECT 1 FROM transcripts WHERE message_id=?1)",
            [self.message.id.to_string()], |row| row.get(0),
        )?;
        if collision {
            return Err(StoreError::CommandPayloadConflict);
        }
        let message_fingerprint =
            crate::pending_messages::triage_message_fingerprint(&self.message)?;
        let initial_message_fingerprint =
            crate::pending_messages::triage_initial_fingerprint(transaction, &self.message)?;
        if retry.is_some()
            && let Some(AwayTriage::Claimed {
                message,
                message_fingerprint,
                ..
            }) = snapshot.away_triage
        {
            crate::pending_messages::remove_claimed_triage(
                transaction,
                hull,
                message,
                message_fingerprint,
            )?;
        }
        crate::pending_messages::insert_pending_in_transaction(transaction, &self.message)?;
        snapshot.away_triage = Some(AwayTriage::Claimed {
            message: self.message.id,
            message_fingerprint,
            initial_message_fingerprint,
            retry,
            retry_payload_hash: retry.map(|_| self.payload_hash()).transpose()?,
            earlier_attempts,
            unattributed_history,
        });
        save_snapshot(transaction, snapshot)?;
        Ok(self.message.id)
    }
}

impl Store {
    /// Marks a new question eligible after its original post-tool hook has completed.
    ///
    /// Missing older state is never promoted. A stale or already settled decision is a no-op.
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
            let mut snapshot = latest_decision(&transaction, decision)?;
            if snapshot.request.scope.project() != project {
                return Err(StoreError::DecisionNotFound);
            }
            let DecisionSource::ToolCall {
                run, attempt, call, ..
            } = source
            else {
                return Err(StoreError::InvalidDecisionState);
            };
            if snapshot.source != Some(source) {
                return Err(StoreError::InvalidDecisionState);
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
                return Err(StoreError::InvalidDecisionState);
            }
            let ready = snapshot.request.state == DecisionState::Open
                && snapshot.away_triage == Some(AwayTriage::HookPending);
            if ready {
                snapshot.away_triage = Some(AwayTriage::Ready);
                save_snapshot(&transaction, &snapshot)?;
            }
            transaction.commit()?;
            Ok(ready)
        })
    }

    /// Atomically claims a decision for Hull and stores the matching pending message.
    ///
    /// Automatic claims require Away and ready state. A local user may explicitly ask again;
    /// the caller must disclose that a previous attempt may still run or have acted.
    ///
    /// # Errors
    /// Returns an error for unauthorized or stale retries, identity collisions or I/O.
    pub fn claim_away_triage(
        &self,
        input: AwayTriageClaim,
    ) -> Result<Option<MessageId>, StoreError> {
        let hull = self.hull_seat_id();
        self.with_connection(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut snapshot = latest_decision(&transaction, input.decision)?;
            if snapshot.request.scope.project() != input.project {
                return Err(StoreError::DecisionNotFound);
            }
            let claimed = match input.mode {
                AwayTriageClaimMode::Automatic { expected_revision } => {
                    let (policy, _) = crate::away::load_presence(&transaction, None)?;
                    let active_project = if let Some(project) = input.project {
                        transaction.query_row(
                            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                            [project.to_string()], |row| row.get(0),
                        )?
                    } else { true };
                    let outstanding = super::triage_status::automatic_outstanding(&transaction, hull)?;
                    if outstanding || !active_project || policy.mode != PresenceMode::Away
                        || snapshot.request.revision != expected_revision
                        || snapshot.request.state != DecisionState::Open
                        || snapshot.request.current_holder() != Some(Actor::User)
                        || snapshot.away_triage != Some(AwayTriage::Ready)
                    {
                        None
                    } else {
                        Some(input.persist(&transaction, &mut snapshot, hull)?)
                    }
                }
                AwayTriageClaimMode::Retry { actor, retry } => {
                    if actor != Actor::User { return Err(StoreError::DecisionNotAuthorized); }
                    if let Some(AwayTriage::Claimed { message, retry: Some(previous), retry_payload_hash, .. }) = snapshot.away_triage
                        && previous.command == retry.command
                    {
                        if previous != retry || retry_payload_hash != Some(input.payload_hash()?) {
                            return Err(StoreError::CommandPayloadConflict);
                        }
                        Some(message)
                    } else {
                        if snapshot.request.state != DecisionState::Open
                            || snapshot.request.current_holder() != Some(Actor::User)
                            || snapshot.request.revision != retry.expected_revision
                            || expectation(snapshot.away_triage) != retry.expected
                        {
                            return Err(StoreError::RevisionConflict);
                        }
                        Some(input.persist(&transaction, &mut snapshot, hull)?)
                    }
                }
            };
            transaction.commit()?;
            Ok(claimed)
        })
    }
}

fn expectation(value: Option<AwayTriage>) -> AwayTriageExpectation {
    match value {
        None => AwayTriageExpectation::Unattributed,
        Some(AwayTriage::HookPending) => AwayTriageExpectation::HookPending,
        Some(AwayTriage::Ready) => AwayTriageExpectation::Ready,
        Some(AwayTriage::Manual) => AwayTriageExpectation::Manual,
        Some(AwayTriage::Claimed { message, .. }) => AwayTriageExpectation::Claimed { message },
    }
}

fn prior_attempt(snapshot: &hull_core::DecisionSnapshot) -> Result<(u64, bool), StoreError> {
    match snapshot.away_triage {
        None => Ok((0, true)),
        Some(AwayTriage::Ready | AwayTriage::Manual | AwayTriage::HookPending) => Ok((0, false)),
        Some(AwayTriage::Claimed {
            earlier_attempts,
            unattributed_history,
            ..
        }) => Ok((
            earlier_attempts
                .checked_add(1)
                .ok_or(StoreError::LimitExceeded)?,
            unattributed_history,
        )),
    }
}
