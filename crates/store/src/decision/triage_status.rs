use super::{
    DecisionReadScope, canonical_projects, latest_decision, validate_read_context,
    validate_snapshot_scope,
};
use crate::{Store, StoreError};
use hull_core::{
    Actor, AwayTriage, AwayTriageDelivery, DecisionId, DecisionSnapshot, Message, MessageId,
    PresenceMode, Role, RunState, SeatId,
};
use rusqlite::{Transaction, TransactionBehavior};

impl Store {
    /// Finds one fingerprint-verified pending triage message for route recovery.
    ///
    /// # Errors
    /// Returns an error if the saved claims or pending messages cannot be read.
    pub fn next_pending_away_triage(&self) -> Result<Option<crate::PendingMessage>, StoreError> {
        let hull = self.hull_seat_id();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let result = {
                let mut statement = transaction.prepare(
                    "SELECT snapshot_json FROM decisions ORDER BY created_at,decision_id",
                )?;
                let mut rows = statement.query([])?;
                let mut selected = None;
                while let Some(row) = rows.next()? {
                    let snapshot: DecisionSnapshot =
                        serde_json::from_str(&row.get::<_, String>(0)?)?;
                    if let Some(AwayTriage::Claimed {
                        message,
                        message_fingerprint,
                        initial_message_fingerprint,
                        ..
                    }) = snapshot.away_triage
                        && delivery(
                            &transaction,
                            hull,
                            message,
                            message_fingerprint,
                            initial_message_fingerprint,
                        )? == AwayTriageDelivery::Queued
                    {
                        selected = crate::pending_messages::read_hull_pending(
                            &transaction,
                            hull,
                            message,
                        )?;
                        break;
                    }
                }
                selected
            };
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Selects one eligible question after earlier typed triage has finished.
    ///
    /// The scan covers Host and every active project; the following claim rechecks all state.
    ///
    /// # Errors
    /// Returns an error if presence or saved decisions cannot be read.
    pub fn next_away_triage(&self) -> Result<Option<DecisionSnapshot>, StoreError> {
        let hull = self.hull_seat_id();
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (policy, _) = crate::away::load_presence(&transaction, None)?;
            if policy.mode != PresenceMode::Away || automatic_outstanding(&transaction, hull)? {
                transaction.commit()?;
                return Ok(None);
            }
            let holder = serde_json::to_string(&Actor::User)?;
            let snapshot = {
                let mut statement = transaction.prepare(
                    "SELECT d.snapshot_json FROM decisions d LEFT JOIN projects p ON p.id=d.project_id
                     WHERE d.state='open' AND d.current_holder_json=?1
                       AND (d.project_id IS NULL OR (p.id IS NOT NULL AND p.archived_at IS NULL))
                     ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id",
                )?;
                let mut rows = statement.query([holder])?;
                let mut selected = None;
                while let Some(row) = rows.next()? {
                    let snapshot: DecisionSnapshot = serde_json::from_str(&row.get::<_, String>(0)?)?;
                    if snapshot.away_triage == Some(AwayTriage::Ready) {
                        selected = Some(snapshot);
                        break;
                    }
                }
                selected
            };
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Reads the latest typed triage delivery without inferring older batch membership.
    ///
    /// `None` means no typed attempt exists. Ambiguous or missing associations are unknown.
    ///
    /// # Errors
    /// Returns an error for a missing decision or a Store failure.
    pub fn away_triage_delivery(
        &self,
        scope: DecisionReadScope<'_>,
        decision: DecisionId,
    ) -> Result<Option<(MessageId, AwayTriageDelivery)>, StoreError> {
        let projects = canonical_projects(scope.authorized_projects, scope.include_host)?;
        if scope
            .project
            .map_or(!scope.include_host, |project| !projects.contains(&project))
        {
            return Err(StoreError::DecisionNotFound);
        }
        let hull = self.hull_seat_id();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_read_context(&transaction, &projects)?;
            let snapshot = latest_decision(&transaction, decision)?;
            if snapshot.request.scope.project() != scope.project {
                return Err(StoreError::DecisionNotFound);
            }
            validate_snapshot_scope(&transaction, &snapshot)?;
            let result = match snapshot.away_triage {
                Some(AwayTriage::Claimed {
                    message,
                    message_fingerprint,
                    initial_message_fingerprint,
                    ..
                }) => Some((
                    message,
                    delivery(
                        &transaction,
                        hull,
                        message,
                        message_fingerprint,
                        initial_message_fingerprint,
                    )?,
                )),
                _ => None,
            };
            transaction.commit()?;
            Ok(result)
        })
    }
}

pub(super) fn automatic_outstanding(
    transaction: &Transaction<'_>,
    hull: SeatId,
) -> Result<bool, StoreError> {
    let mut statement = transaction.prepare("SELECT snapshot_json FROM decisions")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let json: String = row.get(0)?;
        let snapshot: DecisionSnapshot = serde_json::from_str(&json)?;
        if let Some(AwayTriage::Claimed {
            message,
            message_fingerprint,
            initial_message_fingerprint,
            ..
        }) = snapshot.away_triage
            && matches!(
                delivery(
                    transaction,
                    hull,
                    message,
                    message_fingerprint,
                    initial_message_fingerprint
                )?,
                AwayTriageDelivery::Queued
                    | AwayTriageDelivery::Admitted {
                        state: RunState::Running,
                        ..
                    }
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn delivery(
    transaction: &Transaction<'_>,
    hull: SeatId,
    id: MessageId,
    fingerprint: [u8; 32],
    initial_fingerprint: [u8; 32],
) -> Result<AwayTriageDelivery, StoreError> {
    let pending_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM pending_messages WHERE id=?1)",
        [id.to_string()],
        |row| row.get(0),
    )?;
    let pending = crate::pending_messages::read_hull_pending(transaction, hull, id)?;
    let mut statement = transaction.prepare(
        "SELECT r.id,r.state,(r.project_id IS NULL AND r.task_id IS NULL AND r.seat_id=?2 AND t.sequence=1),t.message_json
         FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE t.message_id=?1 LIMIT 2",
    )?;
    let rows = statement
        .query_map(rusqlite::params![id.to_string(), hull.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if pending_exists {
        return match pending {
            Some(message)
                if rows.is_empty()
                    && crate::pending_messages::triage_message_fingerprint(&message)?
                        == fingerprint
                    && crate::pending_messages::triage_initial_fingerprint(
                        transaction,
                        &message,
                    )? == initial_fingerprint =>
            {
                Ok(AwayTriageDelivery::Queued)
            }
            _ => Ok(AwayTriageDelivery::Unknown),
        };
    }
    let [(run, state, target_matches, json)] = rows.as_slice() else {
        return Ok(AwayTriageDelivery::Unknown);
    };
    let message: Message = match serde_json::from_str(json) {
        Ok(message) => message,
        Err(_) => return Ok(AwayTriageDelivery::Unknown),
    };
    if !*target_matches
        || message.id() != id
        || message.role() != Role::User
        || crate::pending_messages::transcript_message_fingerprint(&message)? != initial_fingerprint
    {
        return Ok(AwayTriageDelivery::Unknown);
    }
    let (Ok(run), Ok(state)) = (crate::parse_id(run), crate::runs::parse_run_state(state)) else {
        return Ok(AwayTriageDelivery::Unknown);
    };
    Ok(AwayTriageDelivery::Admitted { run, state })
}
