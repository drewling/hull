use hull_core::{
    Actor, AggregateId, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicy, AwayPolicyEvent,
    DomainEvent, EventCursor, EventEnvelope, JournalScope, PresenceMode, SetPresenceInput,
};
use rusqlite::{Transaction, TransactionBehavior};

use crate::{
    CommitReceipt, Store, StoreError, append_event_with_scope, payload_hash, replay_receipt,
    save_receipt,
};

const MAX_PRESENCE_SCAN_EVENTS: usize = 10_000;
const MAX_PRESENCE_SCAN_BYTES: usize = 32 * 1024 * 1024;

impl Store {
    /// Returns the current app-wide presence policy reconstructed from the durable owner journal.
    ///
    /// # Errors
    /// Returns an error if the owner journal is malformed or exceeds its scan bounds.
    pub fn away_policy(&self) -> Result<AwayPolicy, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (policy, _) = load_presence(&transaction)?;
            transaction.commit()?;
            Ok(policy)
        })
    }

    /// Sets app-wide presence with replay-safe command identity and optimistic revision checking.
    ///
    /// # Errors
    /// Returns an error if authorization, replay, revision, interval, or journal validation fails.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The owned presence command is the Store's immutable input and is consumed by its receipt and persistence path."
    )]
    pub fn set_presence(&self, input: SetPresenceInput) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "set_presence",
            &(
                input.actor,
                input.expected_revision,
                input.mode,
                input.interval,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            if input.actor != Actor::User {
                return Err(StoreError::PresenceNotAuthorized);
            }
            let (current, intervals) = load_presence(&transaction)?;
            if current.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let transition = match (current.mode, input.mode) {
                (PresenceMode::Present, PresenceMode::Present) if input.interval.is_none() => None,
                (PresenceMode::Away, PresenceMode::Away)
                    if input.interval == current.active_interval =>
                {
                    None
                }
                (PresenceMode::Present, PresenceMode::Away) => {
                    let id = input.interval.ok_or(StoreError::AwayPolicyConflict)?;
                    if intervals.iter().any(|interval| interval.id == id) {
                        return Err(StoreError::AwayPolicyConflict);
                    }
                    Some((id, true))
                }
                (PresenceMode::Away, PresenceMode::Present) => {
                    let active = current.active_interval.ok_or(StoreError::MalformedRecord)?;
                    if input.interval != Some(active) {
                        return Err(StoreError::AwayPolicyConflict);
                    }
                    Some((active, false))
                }
                _ => return Err(StoreError::AwayPolicyConflict),
            };
            let Some((interval_id, starting)) = transition else {
                let receipt = CommitReceipt {
                    command_id: input.command_id,
                    first_cursor: None,
                    last_cursor: None,
                    task: None,
                    queue_item: None,
                };
                save_receipt(&transaction, &hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            };
            let revision = current.revision.next().ok_or(StoreError::MalformedRecord)?;
            let change = if starting {
                AwayPolicyEvent::AwayStarted {
                    interval: interval_id,
                    policy_revision: revision,
                }
            } else {
                AwayPolicyEvent::Returned {
                    interval: interval_id,
                    policy_revision: revision,
                }
            };
            // The event's aggregate version is the checked policy revision. AwayPolicy has no ID,
            // so do not use next_aggregate_version(kind, id), whose JSON id lookup cannot match it.
            let event_cursor = append_event_with_scope(
                &transaction,
                JournalScope::OwnerGlobal,
                AggregateId::AwayPolicy,
                revision.get(),
                input.command_id,
                input.actor,
                DomainEvent::AwayPolicyChanged { change },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(event_cursor),
                last_cursor: Some(event_cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns an interval reconstructed from its start and optional return events.
    ///
    /// # Errors
    /// Returns an error if the owner journal is malformed or exceeds its scan bounds.
    pub fn away_interval(&self, id: AwayIntervalId) -> Result<Option<AwayInterval>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, intervals) = load_presence(&transaction)?;
            transaction.commit()?;
            Ok(intervals.into_iter().find(|interval| interval.id == id))
        })
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "This bounded read assembles the authorized presence snapshot and its intervals from one consistent transaction."
)]
pub(super) fn load_presence(
    transaction: &Transaction<'_>,
) -> Result<(AwayPolicy, Vec<AwayInterval>), StoreError> {
    let mut statement = transaction.prepare(
        "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?2 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id IS NULL ORDER BY cursor ASC LIMIT ?1",
    )?;
    let rows = statement.query_map(
        [
            i64::try_from(MAX_PRESENCE_SCAN_EVENTS + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            i64::try_from(MAX_PRESENCE_SCAN_BYTES)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
        ],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    let mut intervals: Vec<AwayInterval> = Vec::new();
    let mut policy = AwayPolicy::default();
    let mut scanned_events = 0usize;
    let mut scanned_bytes = 0usize;
    for row in rows {
        let (stored_cursor, payload, payload_bytes) = row?;
        let payload_bytes = usize::try_from(payload_bytes)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        scanned_events = scanned_events
            .checked_add(1)
            .ok_or(StoreError::LimitExceeded)?;
        scanned_bytes = scanned_bytes
            .checked_add(payload_bytes)
            .ok_or(StoreError::LimitExceeded)?;
        if scanned_events > MAX_PRESENCE_SCAN_EVENTS || scanned_bytes > MAX_PRESENCE_SCAN_BYTES {
            return Err(StoreError::LimitExceeded);
        }
        let payload = payload.ok_or(StoreError::LimitExceeded)?;
        let envelope: EventEnvelope = serde_json::from_str(&payload)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let stored_cursor = u64::try_from(stored_cursor)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        if envelope.cursor.get() != stored_cursor {
            return Err(StoreError::MalformedRecord);
        }
        if envelope.scope != JournalScope::OwnerGlobal {
            return Err(StoreError::MalformedRecord);
        }
        if envelope.aggregate != AggregateId::AwayPolicy {
            continue;
        }
        let event_cursor = envelope.cursor;
        let occurred_at = envelope.occurred_at;
        if envelope.actor != Actor::User {
            return Err(StoreError::MalformedRecord);
        }
        let DomainEvent::AwayPolicyChanged { change } = envelope.event else {
            return Err(StoreError::MalformedRecord);
        };
        match change {
            AwayPolicyEvent::AwayStarted {
                interval,
                policy_revision,
            } => {
                if policy.mode != PresenceMode::Present
                    || policy_revision
                        != policy.revision.next().ok_or(StoreError::MalformedRecord)?
                    || envelope.aggregate_version != policy_revision.get()
                    || intervals.iter().any(|saved| saved.id == interval)
                {
                    return Err(StoreError::MalformedRecord);
                }
                if event_cursor == EventCursor::ZERO {
                    return Err(StoreError::MalformedRecord);
                }
                intervals.push(AwayInterval {
                    id: interval,
                    policy_revision,
                    started_at: envelope.occurred_at,
                    start_cursor: event_cursor,
                    ended: None,
                });
                policy = AwayPolicy {
                    revision: policy_revision,
                    mode: PresenceMode::Away,
                    active_interval: Some(interval),
                };
            }
            AwayPolicyEvent::Returned {
                interval,
                policy_revision,
            } => {
                if policy.mode != PresenceMode::Away
                    || policy.active_interval != Some(interval)
                    || policy_revision
                        != policy.revision.next().ok_or(StoreError::MalformedRecord)?
                    || envelope.aggregate_version != policy_revision.get()
                    || event_cursor == EventCursor::ZERO
                {
                    return Err(StoreError::MalformedRecord);
                }
                let saved = intervals
                    .iter_mut()
                    .find(|saved| saved.id == interval)
                    .ok_or(StoreError::MalformedRecord)?;
                if saved.ended.is_some() {
                    return Err(StoreError::MalformedRecord);
                }
                saved.ended = Some(AwayIntervalEnd {
                    returned_at: occurred_at,
                    end_cursor: event_cursor,
                    policy_revision,
                });
                policy = AwayPolicy {
                    revision: policy_revision,
                    mode: PresenceMode::Present,
                    active_interval: None,
                };
            }
        }
    }
    Ok((policy, intervals))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{AwayIntervalId, AwayPolicyRevision, CommandId};

    #[test]
    fn presence_transitions_replay_exactly_and_survive_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("presence.sqlite3");
        let store = Store::open(&path).unwrap();
        let initial = store.away_policy().unwrap();
        assert_eq!(initial, AwayPolicy::default());

        let interval = AwayIntervalId::new();
        let start = SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: initial.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
        };
        let first_receipt = store.set_presence(start).unwrap();
        assert_eq!(store.set_presence(start).unwrap(), first_receipt);
        assert!(first_receipt.first_cursor.is_some());
        assert_eq!(store.away_policy().unwrap().active_interval, Some(interval));
        let away_noop = store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();
        assert_eq!(away_noop.first_cursor, None);
        assert_eq!(store.away_policy().unwrap().revision.get(), 2);

        let bad_actor = SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        };
        assert!(matches!(
            store.set_presence(bad_actor),
            Err(StoreError::PresenceNotAuthorized)
        ));

        let returned = SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        };
        let return_receipt = store.set_presence(returned).unwrap();
        assert_eq!(store.set_presence(returned).unwrap(), return_receipt);
        assert_eq!(store.away_policy().unwrap().revision.get(), 3);
        drop(store);

        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
        let saved = reopened.away_interval(interval).unwrap().unwrap();
        assert_eq!(saved.start_cursor, first_receipt.first_cursor.unwrap());
        assert_eq!(
            saved.ended.unwrap().end_cursor,
            return_receipt.first_cursor.unwrap()
        );
        assert!(matches!(reopened.set_presence(start), Ok(receipt) if receipt == first_receipt));
        assert!(matches!(
            reopened.set_presence(SetPresenceInput {
                command_id: start.command_id,
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Present,
                interval: None,
            }),
            Err(StoreError::CommandPayloadConflict)
        ));
    }

    #[test]
    fn stale_revision_and_reusing_closed_interval_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("presence.sqlite3")).unwrap();
        let interval = AwayIntervalId::new();
        let start = SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(interval),
        };
        store.set_presence(start).unwrap();
        assert!(matches!(
            store.set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                ..start
            }),
            Err(StoreError::RevisionConflict)
        ));
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Present,
                interval: Some(interval),
            })
            .unwrap();
        assert!(matches!(
            store.set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(3).unwrap(),
                mode: PresenceMode::Away,
                interval: Some(interval),
            }),
            Err(StoreError::AwayPolicyConflict)
        ));
    }
}
