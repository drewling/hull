use hull_core::{SeatId, SeatTurnLimit};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{Store, StoreError};

impl Store {
    /// Persists an unattended tool-round limit for a seat.
    ///
    /// `Limited(n)` caps tool rounds at `n`; `Unlimited` explicitly disables the cap.
    /// A seat without an explicit limit uses the Runtime default.
    ///
    /// # Errors
    /// Returns `SeatNotFound` if the seat does not exist or `LimitExceeded` for a zero limit.
    pub fn set_seat_turn_limit(
        &self,
        seat: SeatId,
        limit: SeatTurnLimit,
    ) -> Result<(), StoreError> {
        let max_rounds = match limit {
            SeatTurnLimit::Limited(0) => {
                return Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                    crate::SeatInputKind::TurnLimit,
                )));
            }
            SeatTurnLimit::Limited(rounds) => i64::try_from(rounds).map_err(|source| {
                StoreError::caused(
                    StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                        crate::SeatInputKind::TurnLimit,
                    )),
                    source,
                )
            })?,
            SeatTurnLimit::Unlimited => 0,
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
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            transaction.execute(
                "UPDATE seats SET max_rounds=?2 WHERE id=?1",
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
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            transaction.execute(
                "UPDATE seats SET max_rounds=NULL WHERE id=?1",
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
                    "SELECT max_rounds FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            value
                .flatten()
                .map(|rounds| match rounds {
                    rounds if rounds > 0 => usize::try_from(rounds)
                        .map(SeatTurnLimit::Limited)
                        .map_err(|source| {
                            StoreError::caused(
                                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                                source,
                            )
                        }),
                    0 => Ok(SeatTurnLimit::Unlimited),
                    _ => Err(StoreError::Persistence(
                        crate::PersistenceError::MalformedRecord,
                    )),
                })
                .transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SeatTurnLimit, Store};
    use hull_core::{ProjectId, SeatId};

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
                .create_project(project, "Turn limits", std::path::Path::new("/project"))
                .unwrap();
            store
                .create_seat(project, limited_seat, "Limited", "worker")
                .unwrap();
            store
                .create_seat(project, unlimited_seat, "Unlimited", "worker")
                .unwrap();
            assert_eq!(store.seat_turn_limit(limited_seat).unwrap(), None);
            assert_eq!(store.seat_turn_limit(SeatId::new()).unwrap(), None);
            assert!(matches!(
                store.set_seat_turn_limit(limited_seat, SeatTurnLimit::Limited(0)),
                Err(crate::StoreError::Team(
                    crate::TeamErrorKind::InvalidSeatInput(crate::SeatInputKind::TurnLimit)
                ))
            ));
            assert!(matches!(
                store.set_seat_turn_limit(SeatId::new(), SeatTurnLimit::Unlimited),
                Err(crate::StoreError::Team(crate::TeamErrorKind::SeatNotFound))
            ));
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
        reopened.clear_seat_turn_limit(unlimited_seat).unwrap();
        assert_eq!(reopened.seat_turn_limit(unlimited_seat).unwrap(), None);
        assert!(matches!(
            reopened.clear_seat_turn_limit(SeatId::new()),
            Err(crate::StoreError::Team(crate::TeamErrorKind::SeatNotFound))
        ));
    }
}
