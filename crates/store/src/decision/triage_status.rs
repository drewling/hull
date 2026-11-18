use crate::{
    Store, StoreError,
    pending_messages::{pending_matches_triage_claim, read_hull_pending},
};
use hull_core::{Actor, AwayTriage, DecisionSnapshot, PresenceMode, SeatId};
use rusqlite::{Transaction, TransactionBehavior};

impl Store {
    /// Finds one exact unadmitted triage message for route recovery.
    ///
    /// # Errors
    /// Returns an error if saved claims or pending messages cannot be read.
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
                    if let Some(AwayTriage::Claimed { message, .. }) = snapshot.away_triage
                        && let Some(pending) = read_hull_pending(&transaction, hull, message)?
                        && pending_matches_triage_claim(&transaction, &pending)?
                    {
                        selected = Some(pending);
                        break;
                    }
                }
                selected
            };
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Selects one eligible question when no exact typed triage message awaits admission.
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
}

pub(super) fn automatic_outstanding(
    transaction: &Transaction<'_>,
    hull: SeatId,
) -> Result<bool, StoreError> {
    let mut statement = transaction.prepare("SELECT snapshot_json FROM decisions")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let snapshot: DecisionSnapshot = serde_json::from_str(&row.get::<_, String>(0)?)?;
        if let Some(AwayTriage::Claimed { message, .. }) = snapshot.away_triage
            && let Some(pending) = read_hull_pending(transaction, hull, message)?
            && pending_matches_triage_claim(transaction, &pending)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}
