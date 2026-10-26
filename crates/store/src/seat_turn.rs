use hull_core::SeatId;
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{Store, StoreError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeatTurnLimit {
    Limited(usize),
    Unlimited,
}

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 24 {
        return Ok(());
    }
    if version != 23 {
        return Err(StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE seat_turn_limits(
             seat_id TEXT PRIMARY KEY REFERENCES seats(id) ON DELETE CASCADE,
             max_rounds INTEGER CHECK(max_rounds IS NULL OR max_rounds > 0)
         );
         PRAGMA user_version=24;",
    )?;
    transaction.commit()?;
    Ok(())
}

impl Store {
    /// Persists an unattended tool-round limit for a seat.
    ///
    /// `Limited(n)` caps tool rounds at `n`; `Unlimited` explicitly disables the cap.
    /// A seat without a row uses the Runtime default.
    ///
    /// # Errors
    /// Returns `SeatNotFound` if the seat does not exist or `LimitExceeded` for a zero limit.
    pub fn set_seat_turn_limit(
        &self,
        seat: SeatId,
        limit: SeatTurnLimit,
    ) -> Result<(), StoreError> {
        let max_rounds = match limit {
            SeatTurnLimit::Limited(0) => return Err(StoreError::InvalidSeatTurnLimit),
            SeatTurnLimit::Limited(rounds) => {
                Some(i64::try_from(rounds).map_err(|source| {
                    StoreError::caused(StoreError::InvalidSeatTurnLimit, source)
                })?)
            }
            SeatTurnLimit::Unlimited => None,
        };
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::SeatNotFound);
            }
            transaction.execute(
                "INSERT INTO seat_turn_limits(seat_id,max_rounds) VALUES (?1,?2)
                 ON CONFLICT(seat_id) DO UPDATE SET max_rounds=excluded.max_rounds",
                params![seat.to_string(), max_rounds],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes a seat's explicit turn limit so the Runtime default applies again.
    ///
    /// # Errors
    /// Returns `SeatNotFound` if the seat does not exist or a Store error if persistence fails.
    pub fn clear_seat_turn_limit(&self, seat: SeatId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::SeatNotFound);
            }
            transaction.execute(
                "DELETE FROM seat_turn_limits WHERE seat_id=?1",
                [seat.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the explicit unattended tool-round limit for a seat, if configured.
    ///
    /// # Errors
    /// Returns a Store error if reading the configuration fails or the stored value is malformed.
    pub fn seat_turn_limit(&self, seat: SeatId) -> Result<Option<SeatTurnLimit>, StoreError> {
        self.with_connection(|connection| {
            let value: Option<Option<i64>> = connection
                .query_row(
                    "SELECT max_rounds FROM seat_turn_limits WHERE seat_id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            value
                .map(|rounds| match rounds {
                    Some(rounds) if rounds > 0 => usize::try_from(rounds)
                        .map(SeatTurnLimit::Limited)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source)),
                    None => Ok(SeatTurnLimit::Unlimited),
                    _ => Err(StoreError::MalformedRecord),
                })
                .transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SeatTurnLimit, Store};
    use hull_core::{CommandId, ProjectId, SeatId};

    #[test]
    fn seat_turn_limit_persists_across_store_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("seat-turn-limit.sqlite3");
        let project = ProjectId::new();
        let limited_seat = SeatId::new();
        let unlimited_seat = SeatId::new();
        {
            let store = Store::open(&database).unwrap();
            store
                .create_project(CommandId::new(), project, "Turn limits")
                .unwrap();
            store
                .create_seat(CommandId::new(), project, limited_seat, "Limited", "worker")
                .unwrap();
            store
                .create_seat(
                    CommandId::new(),
                    project,
                    unlimited_seat,
                    "Unlimited",
                    "worker",
                )
                .unwrap();
            store
                .set_seat_turn_limit(limited_seat, SeatTurnLimit::Limited(7))
                .unwrap();
            store
                .set_seat_turn_limit(unlimited_seat, SeatTurnLimit::Unlimited)
                .unwrap();
        }
        let reopened = Store::open(database).unwrap();
        assert_eq!(
            reopened.seat_turn_limit(limited_seat).unwrap(),
            Some(SeatTurnLimit::Limited(7))
        );
        assert_eq!(
            reopened.seat_turn_limit(unlimited_seat).unwrap(),
            Some(SeatTurnLimit::Unlimited)
        );
        reopened.clear_seat_turn_limit(limited_seat).unwrap();
        assert_eq!(reopened.seat_turn_limit(limited_seat).unwrap(), None);
    }
}
