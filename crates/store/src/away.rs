use hull_core::{
    Actor, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicy, AwayPolicyRevision,
    PresenceMode, SetPresenceInput, Timestamp,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{Store, StoreError, parse_id, parse_timestamp, timestamp_text};

impl Store {
    /// Returns the current app-wide presence policy.
    ///
    /// # Errors
    /// Returns an error if the stored policy is malformed.
    pub fn away_policy(&self) -> Result<AwayPolicy, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (policy, _) = load_presence(&transaction, None)?;
            transaction.commit()?;
            Ok(policy)
        })
    }

    /// Sets app-wide presence with optimistic revision checking.
    ///
    /// # Errors
    /// Returns an error if authorization, revision, or interval validation fails.
    pub fn set_presence(&self, input: SetPresenceInput) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if input.actor != Actor::User {
                return Err(StoreError::Command(crate::CommandErrorKind::Conflict("presence changes require the user actor")));
            }
            let (current, requested) = load_presence(&transaction, input.interval)?;
            if current.revision != input.expected_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let transition = match (current.mode, input.mode) {
                (PresenceMode::Present, PresenceMode::Present) if input.interval.is_none() => None,
                (PresenceMode::Away, PresenceMode::Away) if input.interval == current.active_interval => None,
                (PresenceMode::Present, PresenceMode::Away) => {
                    let id = input.interval.ok_or(StoreError::Command(crate::CommandErrorKind::Conflict("away policy transition conflicts with the current state")))?;
                    if requested.is_some() { return Err(StoreError::Command(crate::CommandErrorKind::Conflict("away policy transition conflicts with the current state"))); }
                    Some((id, true))
                }
                (PresenceMode::Away, PresenceMode::Present) => {
                    let id = current.active_interval.ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
                    if input.interval != Some(id) { return Err(StoreError::Command(crate::CommandErrorKind::Conflict("away policy transition conflicts with the current state"))); }
                    Some((id, false))
                }
                _ => return Err(StoreError::Command(crate::CommandErrorKind::Conflict("away policy transition conflicts with the current state"))),
            };
            let Some((interval, starting)) = transition else {
                transaction.commit()?;
                return Ok(());
            };
            let revision = current.revision.next().ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
            let revision = i64::try_from(revision.get()).map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
            let at = timestamp_text(Timestamp::now());
            let activity_id: i64 = transaction.query_row("SELECT COALESCE(MAX(id),0) FROM activity", [], |row| row.get(0))?;
            if starting {
                transaction.execute("INSERT INTO away_intervals(id,started_at,start_activity_id,start_revision) VALUES(?1,?2,?3,?4)", params![interval.to_string(), at, activity_id, revision])?;
                snapshot_blockers(&transaction, interval)?;
            } else {
                transaction.execute("UPDATE away_intervals SET ended_at=?2,end_activity_id=?3,end_revision=?4 WHERE id=?1", params![interval.to_string(), at, activity_id, revision])?;
            }
            transaction.execute("UPDATE settings SET away=?1,current_interval=?2,revision=?3 WHERE singleton=1", params![starting, starting.then(|| interval.to_string()), revision])?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the most recently returned interval, even when a newer interval is active.
    ///
    /// # Errors
    /// Returns an error if the stored interval is malformed.
    pub fn latest_returned_away_interval(&self) -> Result<Option<AwayInterval>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let id: Option<String> = transaction.query_row("SELECT id FROM away_intervals WHERE ended_at IS NOT NULL ORDER BY end_revision DESC LIMIT 1", [], |row| row.get(0)).optional()?;
            let interval = id.as_deref().map(parse_id).transpose()?;
            let (_, result) = load_presence(&transaction, interval)?;
            transaction.commit()?;
            Ok(result)
        })
    }
}

fn snapshot_blockers(
    transaction: &Transaction<'_>,
    interval_id: AwayIntervalId,
) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE away_intervals SET blockers_json=(
             SELECT json_group_array(json_object(
                 'project_id',project_id,'task_id',id,'title',substr(title,1,513),
                 'blocked_reason',substr(blocked_reason,1,513),'evidence',json(evidence_json)))
             FROM (SELECT * FROM tasks WHERE state='pending' AND blocked_reason IS NOT NULL ORDER BY id)
         ) WHERE id=?1",
        [interval_id.to_string()],
    )?;
    Ok(())
}

pub(super) fn load_presence(
    transaction: &Transaction<'_>,
    requested: Option<AwayIntervalId>,
) -> Result<(AwayPolicy, Option<AwayInterval>), StoreError> {
    let (away, active, revision): (bool, Option<String>, i64) = transaction.query_row(
        "SELECT away,current_interval,revision FROM settings WHERE singleton=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let revision = AwayPolicyRevision::new(
        u64::try_from(revision)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
    )
    .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    let policy = AwayPolicy {
        revision,
        mode: if away {
            PresenceMode::Away
        } else {
            PresenceMode::Present
        },
        active_interval: active.as_deref().map(parse_id).transpose()?,
    };
    let Some(id) = requested else {
        return Ok((policy, None));
    };
    type IntervalRow = (String, i64, Option<String>, Option<i64>);
    let data: Option<IntervalRow> = transaction.query_row(
        "SELECT started_at,start_revision,ended_at,end_revision FROM away_intervals WHERE id=?1",
        [id.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).optional()?;
    let Some((started_at, start_revision, ended_at, end_revision)) = data else {
        return Ok((policy, None));
    };
    let revision = |value: i64| {
        AwayPolicyRevision::new(
            u64::try_from(value)
                .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
        )
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))
    };
    let ended = match (ended_at, end_revision) {
        (None, None) => None,
        (Some(at), Some(version)) => Some(AwayIntervalEnd {
            returned_at: parse_timestamp(&at)?,
            policy_revision: revision(version)?,
        }),
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    Ok((
        policy,
        Some(AwayInterval {
            id,
            policy_revision: revision(start_revision)?,
            started_at: parse_timestamp(&started_at)?,
            ended,
        }),
    ))
}

#[cfg(test)]
mod return_tests;
