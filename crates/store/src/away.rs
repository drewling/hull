use hull_core::{
    Actor, AggregateId, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicy, AwayPolicyEvent,
    DomainEvent, EventCursor, EventEnvelope, JournalScope, PresenceMode, SetPresenceInput,
};
use rusqlite::{Transaction, TransactionBehavior};

use crate::{
    CommitReceipt, Store, StoreError, append_event_with_scope, payload_hash, replay_receipt,
    save_receipt,
};

// The previous bounded scan admitted any single event up to its 32 MiB total byte ceiling.
// Keep that compatibility bound while streaming an otherwise unbounded journal.
const MAX_PRESENCE_EVENT_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

impl Store {
    /// Returns the current app-wide presence policy reconstructed from the durable owner journal.
    ///
    /// # Errors
    /// Returns an error if the owner journal is malformed or an event exceeds its payload bound.
    pub fn away_policy(&self) -> Result<AwayPolicy, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (policy, _) = load_presence(&transaction, None)?;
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
            let (current, requested_interval) = load_presence(&transaction, input.interval)?;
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
                    if requested_interval.is_some() {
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

    /// Returns the most recently returned interval, even when a newer interval is active.
    ///
    /// Returns `None` until the first valid return is recorded. The complete presence journal
    /// is validated in one read transaction, just as for an explicitly requested interval.
    ///
    /// # Errors
    /// Returns an error if the owner journal is malformed or exceeds its per-event bound.
    pub fn latest_returned_away_interval(&self) -> Result<Option<AwayInterval>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, _, returned) = replay_presence(&transaction, None)?;
            transaction.commit()?;
            Ok(returned)
        })
    }

    /// Returns an interval reconstructed from its start and optional return events.
    ///
    /// # Errors
    /// Returns an error if the owner journal is malformed or an event exceeds its payload bound.
    pub fn away_interval(&self, id: AwayIntervalId) -> Result<Option<AwayInterval>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (_, interval) = load_presence(&transaction, Some(id))?;
            transaction.commit()?;
            Ok(interval)
        })
    }
}

pub(super) fn load_presence(
    transaction: &Transaction<'_>,
    requested_interval: Option<AwayIntervalId>,
) -> Result<(AwayPolicy, Option<AwayInterval>), StoreError> {
    let (policy, requested, _) = replay_presence(transaction, requested_interval)?;
    Ok((policy, requested))
}

#[allow(
    clippy::too_many_lines,
    reason = "This bounded read validates presence history and reconstructs requested and returned intervals in one transaction."
)]
fn replay_presence(
    transaction: &Transaction<'_>,
    requested_interval: Option<AwayIntervalId>,
) -> Result<(AwayPolicy, Option<AwayInterval>, Option<AwayInterval>), StoreError> {
    let max_event_bytes = i64::try_from(MAX_PRESENCE_EVENT_PAYLOAD_BYTES)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let duplicate_interval: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE project_id IS NULL AND CASE WHEN length(CAST(payload AS BLOB))<=?1 THEN json_extract(payload,'$.aggregate.kind')='away_policy' AND json_extract(payload,'$.event.kind')='away_policy_changed' AND json_extract(payload,'$.event.data.change.kind')='away_started' ELSE 0 END GROUP BY CASE WHEN length(CAST(payload AS BLOB))<=?1 THEN json_extract(payload,'$.event.data.change.interval') END HAVING COUNT(*)>1)",
        [max_event_bytes],
        |row| row.get(0),
    )?;
    if duplicate_interval {
        return Err(StoreError::MalformedRecord);
    }
    let mut statement = transaction.prepare(
        "SELECT cursor,CASE WHEN length(CAST(payload AS BLOB))<=?1 THEN payload END,length(CAST(payload AS BLOB)) FROM events WHERE project_id IS NULL ORDER BY cursor ASC",
    )?;
    let rows = statement.query_map([max_event_bytes], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut requested: Option<AwayInterval> = None;
    let mut active: Option<AwayInterval> = None;
    let mut latest_returned = None;
    let mut policy = AwayPolicy::default();
    for row in rows {
        let (stored_cursor, payload, payload_bytes) = row?;
        let payload_bytes = usize::try_from(payload_bytes)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        if payload_bytes > MAX_PRESENCE_EVENT_PAYLOAD_BYTES {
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
                    || (requested_interval == Some(interval) && requested.is_some())
                {
                    return Err(StoreError::MalformedRecord);
                }
                if event_cursor == EventCursor::ZERO {
                    return Err(StoreError::MalformedRecord);
                }
                let started = AwayInterval {
                    id: interval,
                    policy_revision,
                    started_at: occurred_at,
                    start_cursor: event_cursor,
                    ended: None,
                };
                if requested_interval == Some(interval) {
                    requested = Some(started.clone());
                }
                active = Some(started);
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
                let mut returned = active.take().ok_or(StoreError::MalformedRecord)?;
                returned.ended = Some(AwayIntervalEnd {
                    returned_at: occurred_at,
                    end_cursor: event_cursor,
                    policy_revision,
                });
                if requested_interval == Some(interval) {
                    requested = Some(returned.clone());
                }
                latest_returned = Some(returned);
                policy = AwayPolicy {
                    revision: policy_revision,
                    mode: PresenceMode::Present,
                    active_interval: None,
                };
            }
        }
    }
    Ok((policy, requested, latest_returned))
}

#[cfg(test)]
#[path = "away_return_tests.rs"]
mod return_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        AggregateId, AwayIntervalId, AwayPolicyRevision, CommandId, DomainEvent, EventCursor,
        EventEnvelope, EventId, JournalScope, ModelScope, ModelSourceId, ModelStateRevision,
        ProjectId, Timestamp, UserModelChange, UserModelEvent, UserModelId,
    };
    use rusqlite::params;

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

    #[test]
    fn presence_policy_scans_beyond_the_old_total_event_limit() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("presence-scan.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "presence scan")
            .unwrap();
        let interval = AwayIntervalId::new();
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(interval),
            })
            .unwrap();
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Present,
                interval: Some(interval),
            })
            .unwrap();
        drop(store);

        append_owner_global_user_model_events(&database, 10_001);

        let store = Store::open(&database).unwrap();
        assert_eq!(store.away_policy().unwrap().revision.get(), 3);
        assert_eq!(store.away_policy().unwrap().mode, PresenceMode::Present);
        assert_eq!(store.away_interval(interval).unwrap().unwrap().id, interval);
    }

    #[test]
    fn presence_policy_keeps_accepting_events_larger_than_one_megabyte() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("large-presence-event.sqlite3");
        let store = Store::open(&database).unwrap();
        drop(store);

        append_owner_global_user_model_events(&database, 1);
        let connection = rusqlite::Connection::open(&database).unwrap();
        let padding = " ".repeat(1024 * 1024 + 1);
        connection
            .execute(
                "UPDATE events SET payload=payload || ?1 WHERE cursor=(SELECT MAX(cursor) FROM events)",
                [padding],
            )
            .unwrap();
        drop(connection);

        let reopened = Store::open(&database).unwrap();
        assert_eq!(reopened.away_policy().unwrap(), AwayPolicy::default());
    }

    #[test]
    fn duplicate_historical_interval_ids_fail_closed() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("duplicate-presence.sqlite3");
        let store = Store::open(&database).unwrap();
        let first_interval = AwayIntervalId::new();
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::FIRST,
                mode: PresenceMode::Away,
                interval: Some(first_interval),
            })
            .unwrap();
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(2).unwrap(),
                mode: PresenceMode::Present,
                interval: Some(first_interval),
            })
            .unwrap();
        let second_interval = AwayIntervalId::new();
        let second_start = store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(3).unwrap(),
                mode: PresenceMode::Away,
                interval: Some(second_interval),
            })
            .unwrap();
        drop(store);

        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "UPDATE events SET payload=json_set(payload,'$.event.data.change.interval',?1) WHERE cursor=?2",
                params![
                    first_interval.to_string(),
                    i64::try_from(second_start.first_cursor.unwrap().get()).unwrap(),
                ],
            )
            .unwrap();
        drop(connection);

        let store = Store::open(&database).unwrap();
        assert!(matches!(
            store.away_interval(first_interval),
            Err(StoreError::MalformedRecord)
        ));
    }

    fn append_owner_global_user_model_events(database: &std::path::Path, count: usize) {
        let mut connection = rusqlite::Connection::open(database).unwrap();
        let highest_cursor: i64 = connection
            .query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
                row.get(0)
            })
            .unwrap();
        let transaction = connection.transaction().unwrap();
        {
            let mut statement = transaction
                .prepare("INSERT INTO events(cursor,event_id,project_id,payload) VALUES(?1,lower(hex(randomblob(16))),NULL,?2)")
                .unwrap();
            for offset in 1..=count {
                let cursor = EventCursor::new(
                    u64::try_from(highest_cursor + i64::try_from(offset).unwrap()).unwrap(),
                );
                let command = CommandId::new();
                let actor = Actor::User;
                let envelope = EventEnvelope {
                    id: EventId::new(),
                    cursor,
                    schema_version: 1,
                    scope: JournalScope::OwnerGlobal,
                    aggregate: AggregateId::UserModel(UserModelId::new()),
                    aggregate_version: 1,
                    correlation: command,
                    causation: None,
                    actor,
                    occurred_at: Timestamp::from_utc(chrono::Utc::now()),
                    event: DomainEvent::UserModelChanged {
                        change: UserModelChange {
                            command,
                            actor,
                            scope: ModelScope::OwnerGlobal,
                            state_revision: ModelStateRevision::new(1),
                            occurred_at: Timestamp::from_utc(chrono::Utc::now()),
                            event: UserModelEvent::ModelSourceRemoved {
                                source: ModelSourceId::new(),
                            },
                        },
                    },
                };
                statement
                    .execute(params![
                        i64::try_from(cursor.get()).unwrap(),
                        serde_json::to_string(&envelope).unwrap(),
                    ])
                    .unwrap();
            }
        }
        transaction.commit().unwrap();
    }
}
