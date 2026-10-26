use super::{OwnerFence, Store, StoreError, Timestamp, is_unexpired, validate_fence};
use hull_core::{Generation, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerLease {
    pub fence: OwnerFence,
    pub expires_at: Timestamp,
}

impl Store {
    /// Acquires or replaces an expired owner lease with a strictly newer generation.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is unexpired, the expiry is invalid, or database access fails.
    pub fn acquire_owner(
        &self,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<(i64, String)> = transaction.query_row(
                "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                [seat.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let generation = match existing {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => return Err(StoreError::StaleFence),
                Some((generation, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                None => 1,
            };
            transaction.execute(
                "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                params![seat.to_string(), generation, holder, expires_at.as_utc().to_rfc3339()],
            )?;
            transaction.commit()?;
            let generation = Generation::new(
                u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            )
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            Ok(OwnerLease { fence: OwnerFence::new(seat, generation), expires_at })
        })
    }

    /// Extends a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the fence is expired, superseded, or held by another
    /// coordinator, and a database error if the update fails.
    pub fn renew_owner(
        &self,
        fence: OwnerFence,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2 AND holder=?4",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                    expires_at.as_utc().to_rfc3339(),
                    holder,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            transaction.commit()?;
            Ok(OwnerLease { fence, expires_at })
        })
    }

    /// Releases a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the fence is expired, superseded, or held by another
    /// coordinator, and a database error if the update fails.
    pub fn release_owner(&self, fence: OwnerFence, holder: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?4 WHERE seat_id=?1 AND generation=?2 AND holder=?3",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                    holder,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            transaction.commit()?;
            Ok(())
        })
    }
}
