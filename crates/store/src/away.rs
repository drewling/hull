use hull_core::{
    Actor, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicy, AwayPolicyEvent,
    AwayPolicyRevision, DomainEvent, EventCursor, EventEnvelope, JournalScope, PresenceMode,
    SetPresenceInput,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{
    MAX_PROJECT_LIST_LIMIT, MAX_WORK_OUTCOME_EVIDENCE_REFS, Store, StoreError,
    append_event_with_scope, parse_id, parse_timestamp, timestamp_text,
    work_snapshot::MAX_WORK_EVIDENCE_BYTES,
};

pub(super) const AWAY_BLOCKER_SNAPSHOT_BYTE_LIMIT: usize = 32 * 1024 * 1024;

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
                return Err(StoreError::PresenceNotAuthorized);
            }
            let (current, requested) = load_presence(&transaction, input.interval)?;
            if current.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let transition = match (current.mode, input.mode) {
                (PresenceMode::Present, PresenceMode::Present) if input.interval.is_none() => None,
                (PresenceMode::Away, PresenceMode::Away) if input.interval == current.active_interval => None,
                (PresenceMode::Present, PresenceMode::Away) => {
                    let id = input.interval.ok_or(StoreError::AwayPolicyConflict)?;
                    if requested.is_some() { return Err(StoreError::AwayPolicyConflict); }
                    Some((id, true))
                }
                (PresenceMode::Away, PresenceMode::Present) => {
                    let id = current.active_interval.ok_or(StoreError::MalformedRecord)?;
                    if input.interval != Some(id) { return Err(StoreError::AwayPolicyConflict); }
                    Some((id, false))
                }
                _ => return Err(StoreError::AwayPolicyConflict),
            };
            let Some((interval, starting)) = transition else {
                transaction.commit()?;
                return Ok(());
            };
            let revision = current.revision.next().ok_or(StoreError::MalformedRecord)?;
            let change = if starting {
                AwayPolicyEvent::AwayStarted { interval, policy_revision: revision }
            } else {
                AwayPolicyEvent::Returned { interval, policy_revision: revision }
            };
            let cursor = append_event_with_scope(
                &transaction, JournalScope::OwnerGlobal, input.actor, DomainEvent::AwayPolicyChanged { change },
            )?;
            let cursor = i64::try_from(cursor.get()).map_err(|_| StoreError::MalformedRecord)?;
            let revision = i64::try_from(revision.get()).map_err(|_| StoreError::MalformedRecord)?;
            let payload: String = transaction.query_row("SELECT payload FROM events WHERE cursor=?1", [cursor], |row| row.get(0))?;
            let event: EventEnvelope = serde_json::from_str(&payload)?;
            let at = timestamp_text(event.occurred_at);
            if starting {
                transaction.execute("INSERT INTO away_intervals(id,started_at,start_cursor,start_revision) VALUES(?1,?2,?3,?4)", params![interval.to_string(), at, cursor, revision])?;
                snapshot_blockers(&transaction, interval)?;
            } else {
                transaction.execute("UPDATE away_intervals SET ended_at=?2,end_cursor=?3,end_revision=?4 WHERE id=?1", params![interval.to_string(), at, cursor, revision])?;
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
            let id: Option<String> = transaction.query_row("SELECT id FROM away_intervals WHERE ended_at IS NOT NULL ORDER BY end_cursor DESC LIMIT 1", [], |row| row.get(0)).optional()?;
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
    let blocker_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM tasks WHERE state='pending' AND blocked_reason IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    if usize::try_from(blocker_count)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
        > MAX_PROJECT_LIST_LIMIT
    {
        return Err(StoreError::LimitExceeded);
    }
    let evidence_bytes = i64::try_from(MAX_WORK_EVIDENCE_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let evidence_count = i64::try_from(MAX_WORK_OUTCOME_EVIDENCE_REFS)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let oversized: bool = transaction.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM tasks
             WHERE state='pending' AND blocked_reason IS NOT NULL
               AND CASE WHEN length(CAST(evidence_json AS BLOB))<=?1 THEN
                   CASE WHEN json_array_length(evidence_json)>?2 THEN 1 ELSE 0 END
               ELSE 1 END=1
         )",
        params![evidence_bytes, evidence_count],
        |row| row.get(0),
    )?;
    if oversized {
        return Err(StoreError::LimitExceeded);
    }
    let snapshot_bytes: i64 = transaction.query_row(
        "SELECT COALESCE(SUM(length(CAST(evidence_json AS BLOB))),0)
         FROM tasks WHERE state='pending' AND blocked_reason IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    let snapshot_byte_limit = i64::try_from(AWAY_BLOCKER_SNAPSHOT_BYTE_LIMIT)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    if snapshot_bytes > snapshot_byte_limit {
        return Err(StoreError::LimitExceeded);
    }
    transaction.execute(
        "UPDATE away_intervals SET blockers_json=(
             SELECT json_group_array(json_object(
                 'project_id',project_id,'task_id',id,'title',substr(title,1,513),
                 'blocked_reason',substr(blocked_reason,1,513),'evidence',json(evidence_json)))
             FROM (SELECT * FROM tasks WHERE state='pending' AND blocked_reason IS NOT NULL ORDER BY id)
         ) WHERE id=?1",
        [interval_id.to_string()],
    )?;
    let stored_bytes: i64 = transaction.query_row(
        "SELECT length(CAST(blockers_json AS BLOB)) FROM away_intervals WHERE id=?1",
        [interval_id.to_string()],
        |row| row.get(0),
    )?;
    if stored_bytes > snapshot_byte_limit {
        return Err(StoreError::LimitExceeded);
    }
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
    let revision =
        AwayPolicyRevision::new(u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?)
            .map_err(|_| StoreError::MalformedRecord)?;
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
    type IntervalRow = (String, i64, i64, Option<String>, Option<i64>, Option<i64>);
    let data: Option<IntervalRow> = transaction.query_row(
        "SELECT started_at,start_cursor,start_revision,ended_at,end_cursor,end_revision FROM away_intervals WHERE id=?1",
        [id.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
    ).optional()?;
    let Some((started_at, start_cursor, start_revision, ended_at, end_cursor, end_revision)) = data
    else {
        return Ok((policy, None));
    };
    let revision = |value: i64| {
        AwayPolicyRevision::new(u64::try_from(value).map_err(|_| StoreError::MalformedRecord)?)
            .map_err(|_| StoreError::MalformedRecord)
    };
    let cursor = |value: i64| {
        u64::try_from(value)
            .map(EventCursor::new)
            .map_err(|_| StoreError::MalformedRecord)
    };
    let ended = match (ended_at, end_cursor, end_revision) {
        (None, None, None) => None,
        (Some(at), Some(position), Some(version)) => Some(AwayIntervalEnd {
            returned_at: parse_timestamp(&at)?,
            end_cursor: cursor(position)?,
            policy_revision: revision(version)?,
        }),
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok((
        policy,
        Some(AwayInterval {
            id,
            policy_revision: revision(start_revision)?,
            started_at: parse_timestamp(&started_at)?,
            start_cursor: cursor(start_cursor)?,
            ended,
        }),
    ))
}

#[cfg(test)]
mod return_tests;
