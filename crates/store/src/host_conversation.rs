use crate::{Store, StoreError};
use hull_core::{CommandId, ContentHash};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

pub const MAX_HOST_CONVERSATION_TEXT_BYTES: usize = 64 * 1024;

type PersistedAdmission = (String, String, Option<String>, String, Option<String>);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostConversationDraft {
    pub revision: u64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostConversationTurnState {
    Pending,
    Completed,
    Failed,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostConversationTurn {
    pub command_id: CommandId,
    pub user_text: String,
    pub assistant_text: Option<String>,
    pub state: HostConversationTurnState,
    pub failure: Option<String>,
}

/// The result of reconciling a failed submission that may not have been admitted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostConversationTurnRecovery {
    /// This transaction inserted the durable not-sent failure row.
    InsertedFailed(HostConversationTurn),
    /// A matching command row already existed and was returned without mutation.
    Existing(HostConversationTurn),
}

impl Store {
    /// Loads the saved draft, or an empty initial draft.
    ///
    /// # Errors
    /// Returns an error if Store access, SQL, or revision decoding fails.
    pub fn host_conversation_draft(&self) -> Result<HostConversationDraft, StoreError> {
        self.with_connection(|connection| {
            Ok(connection
                .query_row(
                    "SELECT revision,text FROM host_conversation_draft WHERE singleton=1",
                    [],
                    |row| {
                        let revision: i64 = row.get(0)?;
                        Ok(HostConversationDraft {
                            revision: u64::try_from(revision).map_err(|_| {
                                rusqlite::Error::IntegralValueOutOfRange(0, revision)
                            })?,
                            text: row.get(1)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or_default())
        })
    }

    /// Revision ordering prevents a delayed asynchronous save from replacing a newer draft.
    ///
    /// # Errors
    /// Rejects zero or unrepresentable revisions and oversized text; propagates Store/SQL errors.
    pub fn save_host_conversation_draft(
        &self,
        revision: u64,
        text: &str,
    ) -> Result<(), StoreError> {
        if revision == 0 || text.len() > MAX_HOST_CONVERSATION_TEXT_BYTES {
            return Err(StoreError::InvalidHostConversation);
        }
        let revision = i64::try_from(revision).map_err(|_| StoreError::InvalidHostConversation)?;
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO host_conversation_draft(singleton,revision,text) VALUES (1,?1,?2)
                 ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,text=excluded.text
                 WHERE excluded.revision>host_conversation_draft.revision",
                params![revision, text],
            )?;
            Ok(())
        })
    }

    /// Converts any turn left pending by a process exit into an explicit uncertain outcome.
    ///
    /// # Errors
    /// Returns an error if Store access or the recovery transaction fails.
    pub fn recover_pending_host_conversation_turns(&self) -> Result<usize, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let recovered = transaction.execute(
                "UPDATE host_conversation_turns SET state='uncertain' WHERE state='pending'",
                [],
            )?;
            transaction.commit()?;
            Ok(recovered)
        })
    }

    /// Persists one host conversation turn before provider dispatch. Replaying the same command
    /// and text returns its existing state; reusing a command ID for different text fails.
    ///
    /// # Errors
    /// Rejects invalid text, conflicting command payloads, malformed records, or Store/SQL failure.
    pub fn begin_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: &str,
    ) -> Result<(HostConversationTurn, bool), StoreError> {
        let user_text = validate_text(user_text)?;
        let payload_hash = ContentHash::sha256(user_text.as_bytes()).to_string();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let prior: Option<PersistedAdmission> = transaction
                .query_row(
                    "SELECT payload_hash,user_text,assistant_text,state,failure
                           FROM host_conversation_turns WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((prior_hash, prior_text, assistant_text, state, failure)) = prior {
                if prior_hash != payload_hash || prior_text != user_text {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let turn = HostConversationTurn {
                    command_id,
                    user_text: prior_text,
                    assistant_text,
                    state: parse_state(&state)?,
                    failure,
                };
                transaction.commit()?;
                return Ok((turn, false));
            }
            transaction.execute(
                "INSERT INTO host_conversation_turns
                    (command_id,payload_hash,user_text,state,created_at)
                 VALUES (?1,?2,?3,'pending',?4)",
                params![
                    command_id.to_string(),
                    payload_hash,
                    user_text,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            transaction.commit()?;
            Ok((
                HostConversationTurn {
                    command_id,
                    user_text,
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                },
                true,
            ))
        })
    }

    /// Atomically records a not-admitted failure unless this command was already admitted.
    ///
    /// Admission and recovery use the same immediate transaction and command primary key, so
    /// either this failure row wins and a late admission replays it, or a prior admission wins
    /// and its exact persisted state is returned unchanged. This method never changes the saved
    /// draft and never dispatches provider work.
    ///
    /// # Errors
    /// Rejects invalid user text, conflicting command payloads, invalid failure text when a new
    /// row is needed, malformed existing records, or Store/SQL failure.
    pub fn record_unadmitted_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: &str,
        failure: &str,
    ) -> Result<HostConversationTurnRecovery, StoreError> {
        let user_text = validate_text(user_text)?;
        let payload_hash = ContentHash::sha256(user_text.as_bytes()).to_string();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let prior: Option<PersistedAdmission> = transaction
                .query_row(
                    "SELECT payload_hash,user_text,assistant_text,state,failure
                           FROM host_conversation_turns WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((prior_hash, prior_text, assistant_text, state, prior_failure)) = prior {
                if prior_hash != payload_hash || prior_text != user_text {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let turn = HostConversationTurn {
                    command_id,
                    user_text: prior_text,
                    assistant_text,
                    state: parse_state(&state)?,
                    failure: prior_failure,
                };
                transaction.commit()?;
                return Ok(HostConversationTurnRecovery::Existing(turn));
            }

            let failure = validate_text(failure)?;
            transaction.execute(
                "INSERT INTO host_conversation_turns
                    (command_id,payload_hash,user_text,state,failure,created_at)
                 VALUES (?1,?2,?3,'failed',?4,?5)",
                params![
                    command_id.to_string(),
                    payload_hash,
                    user_text,
                    failure,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            transaction.commit()?;
            Ok(HostConversationTurnRecovery::InsertedFailed(
                HostConversationTurn {
                    command_id,
                    user_text,
                    assistant_text: None,
                    state: HostConversationTurnState::Failed,
                    failure: Some(failure),
                },
            ))
        })
    }

    /// Commits a provider response once. An identical retry is harmless; conflicting responses
    /// or completion after a recorded failure are rejected.
    ///
    /// # Errors
    /// Rejects invalid text, absent or conflicting turns, malformed state, or Store/SQL failure.
    pub fn complete_host_conversation_turn(
        &self,
        command_id: CommandId,
        assistant_text: &str,
    ) -> Result<HostConversationTurn, StoreError> {
        let assistant_text = validate_text(assistant_text)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let prior: Option<(String, Option<String>, String, Option<String>)> = transaction
                .query_row(
                    "SELECT user_text,assistant_text,state,failure
                       FROM host_conversation_turns WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((user_text, prior_assistant, state, failure)) = prior else {
                return Err(StoreError::InvalidTransition);
            };
            match parse_state(&state)? {
                HostConversationTurnState::Pending => {
                    transaction.execute(
                        "UPDATE host_conversation_turns
                            SET assistant_text=?2,state='completed'
                          WHERE command_id=?1 AND state='pending'",
                        params![command_id.to_string(), assistant_text],
                    )?;
                }
                HostConversationTurnState::Completed
                    if prior_assistant.as_deref() == Some(assistant_text.as_str()) => {}
                _ => return Err(StoreError::InvalidTransition),
            }
            transaction.commit()?;
            Ok(HostConversationTurn {
                command_id,
                user_text,
                assistant_text: Some(assistant_text),
                state: HostConversationTurnState::Completed,
                failure,
            })
        })
    }

    /// Records a bounded, user-safe provider failure for an admitted host turn.
    ///
    /// # Errors
    /// Rejects invalid failure text, absent or conflicting turns, or Store/SQL failure.
    pub fn fail_host_conversation_turn(
        &self,
        command_id: CommandId,
        failure: &str,
    ) -> Result<HostConversationTurn, StoreError> {
        let failure = validate_text(failure)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let prior: Option<(String, Option<String>, String, Option<String>)> = transaction
                .query_row(
                    "SELECT user_text,assistant_text,state,failure
                       FROM host_conversation_turns WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((user_text, assistant_text, state, prior_failure)) = prior else {
                return Err(StoreError::InvalidTransition);
            };
            match parse_state(&state)? {
                HostConversationTurnState::Pending => {
                    transaction.execute(
                        "UPDATE host_conversation_turns SET state='failed',failure=?2
                          WHERE command_id=?1 AND state='pending'",
                        params![command_id.to_string(), failure],
                    )?;
                }
                HostConversationTurnState::Failed
                    if prior_failure.as_deref() == Some(failure.as_str()) => {}
                _ => return Err(StoreError::InvalidTransition),
            }
            transaction.commit()?;
            Ok(HostConversationTurn {
                command_id,
                user_text,
                assistant_text,
                state: HostConversationTurnState::Failed,
                failure: Some(failure),
            })
        })
    }

    /// Marks provider work as uncertain after restart; it is never silently replayed.
    ///
    /// # Errors
    /// Returns an error if Store access or the update fails.
    pub fn mark_host_conversation_turn_uncertain(
        &self,
        command_id: CommandId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE host_conversation_turns SET state='uncertain'
                  WHERE command_id=?1 AND state='pending'",
                [command_id.to_string()],
            )?;
            Ok(())
        })
    }

    /// Loads the saved host transcript in stable creation order.
    ///
    /// # Errors
    /// Returns an error on Store/SQL failure or malformed saved identities or states.
    pub fn host_conversation_history(&self) -> Result<Vec<HostConversationTurn>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT command_id,user_text,assistant_text,state,failure
                   FROM host_conversation_turns ORDER BY rowid",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (id, user_text, assistant_text, state, failure) = row?;
                Ok(HostConversationTurn {
                    command_id: serde_json::from_value(serde_json::Value::String(id))?,
                    user_text,
                    assistant_text,
                    state: parse_state(&state)?,
                    failure,
                })
            })
            .collect()
        })
    }
}

fn validate_text(value: &str) -> Result<String, StoreError> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_HOST_CONVERSATION_TEXT_BYTES {
        return Err(StoreError::InvalidHostConversation);
    }
    Ok(value.to_owned())
}

fn parse_state(value: &str) -> Result<HostConversationTurnState, StoreError> {
    match value {
        "pending" => Ok(HostConversationTurnState::Pending),
        "completed" => Ok(HostConversationTurnState::Completed),
        "failed" => Ok(HostConversationTurnState::Failed),
        "uncertain" => Ok(HostConversationTurnState::Uncertain),
        _ => Err(StoreError::MalformedRecord),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    #[test]
    fn draft_survives_reopen_and_older_saves_cannot_replace_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("draft.sqlite3");
        let store = Store::open(&path).unwrap();
        store
            .save_host_conversation_draft(1, "first draft")
            .unwrap();
        store
            .save_host_conversation_draft(3, "latest draft\n")
            .unwrap();
        store
            .save_host_conversation_draft(2, "delayed draft")
            .unwrap();
        drop(store);

        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened.host_conversation_draft().unwrap(),
            HostConversationDraft {
                revision: 3,
                text: "latest draft\n".into(),
            }
        );
        reopened.save_host_conversation_draft(4, "").unwrap();
        assert_eq!(reopened.host_conversation_draft().unwrap().text, "");
    }

    #[test]
    fn host_turn_is_durable_and_command_replay_never_admits_twice() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let path = directory.path().join("host.sqlite3");
        let command_id = CommandId::new();

        let store = Store::open(&path).expect("open Store");
        let (admitted, is_new) = store
            .begin_host_conversation_turn(command_id, "  Hello Hull  ")
            .expect("admit host turn");
        assert!(is_new);
        assert_eq!(admitted.user_text, "Hello Hull");
        store
            .complete_host_conversation_turn(command_id, "Hello!")
            .expect("complete host turn");
        let interrupted_command = CommandId::new();
        store
            .begin_host_conversation_turn(interrupted_command, "Interrupted")
            .expect("admit interrupted turn");
        drop(store);

        let reopened = Store::open(&path).expect("reopen Store");
        assert_eq!(
            reopened.recover_pending_host_conversation_turns().unwrap(),
            1
        );
        let (replayed, is_new) = reopened
            .begin_host_conversation_turn(command_id, "Hello Hull")
            .expect("replay same command");
        assert!(!is_new);
        assert_eq!(replayed.state, HostConversationTurnState::Completed);
        assert_eq!(replayed.assistant_text.as_deref(), Some("Hello!"));
        let history = reopened.host_conversation_history().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0], replayed);
        assert_eq!(history[1].command_id, interrupted_command);
        assert_eq!(history[1].state, HostConversationTurnState::Uncertain);
        assert!(matches!(
            reopened.begin_host_conversation_turn(command_id, "different text"),
            Err(StoreError::CommandPayloadConflict)
        ));
    }

    #[test]
    fn unadmitted_recovery_is_durable_and_preserves_the_newer_draft() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let path = directory.path().join("recovery.sqlite3");
        let command_id = CommandId::new();
        let store = Store::open(&path).expect("open Store");
        store
            .save_host_conversation_draft(8, "newer draft")
            .expect("save newer draft");

        let HostConversationTurnRecovery::InsertedFailed(inserted) = store
            .record_unadmitted_host_conversation_turn(
                command_id,
                "  submitted text  ",
                "The request was not sent.",
            )
            .expect("record recovery failure")
        else {
            panic!("first recovery must insert the failure");
        };
        assert_eq!(inserted.user_text, "submitted text");
        assert_eq!(inserted.state, HostConversationTurnState::Failed);
        assert_eq!(
            inserted.failure.as_deref(),
            Some("The request was not sent.")
        );
        drop(store);
        let store = Store::open(&path).expect("reopen Store");
        assert_eq!(
            store
                .record_unadmitted_host_conversation_turn(
                    command_id,
                    "submitted text",
                    "a later recovery message",
                )
                .expect("replay recovery"),
            HostConversationTurnRecovery::Existing(inserted.clone())
        );
        assert_eq!(
            store
                .begin_host_conversation_turn(command_id, "submitted text")
                .expect("late admission replays recovery"),
            (inserted.clone(), false)
        );
        assert_eq!(store.host_conversation_history().unwrap(), vec![inserted]);
        assert_eq!(
            store.host_conversation_draft().unwrap(),
            HostConversationDraft {
                revision: 8,
                text: "newer draft".into(),
            }
        );
    }

    #[test]
    fn recovery_returns_existing_turns_unchanged_in_every_state() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let store = Store::open(directory.path().join("existing.sqlite3")).expect("open Store");

        let (pending, _) = store
            .begin_host_conversation_turn(CommandId::new(), "pending")
            .unwrap();
        let completed_id = CommandId::new();
        store
            .begin_host_conversation_turn(completed_id, "completed")
            .unwrap();
        let completed = store
            .complete_host_conversation_turn(completed_id, "answer")
            .unwrap();
        let failed_id = CommandId::new();
        store
            .begin_host_conversation_turn(failed_id, "failed")
            .unwrap();
        let failed = store
            .fail_host_conversation_turn(failed_id, "original failure")
            .unwrap();
        let uncertain_id = CommandId::new();
        store
            .begin_host_conversation_turn(uncertain_id, "uncertain")
            .unwrap();
        store
            .mark_host_conversation_turn_uncertain(uncertain_id)
            .unwrap();
        let uncertain = store
            .host_conversation_history()
            .unwrap()
            .into_iter()
            .find(|turn| turn.command_id == uncertain_id)
            .unwrap();

        for expected in [pending, completed, failed, uncertain] {
            assert_eq!(
                store
                    .record_unadmitted_host_conversation_turn(
                        expected.command_id,
                        &expected.user_text,
                        "recovery failure must not replace an admitted turn",
                    )
                    .unwrap(),
                HostConversationTurnRecovery::Existing(expected)
            );
        }
        assert_eq!(store.host_conversation_history().unwrap().len(), 4);
    }

    #[test]
    fn unadmitted_recovery_rejects_a_conflicting_command_payload() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let store = Store::open(directory.path().join("conflict.sqlite3")).expect("open Store");
        let command_id = CommandId::new();
        store
            .record_unadmitted_host_conversation_turn(command_id, "original", "not sent")
            .unwrap();

        assert!(matches!(
            store.record_unadmitted_host_conversation_turn(command_id, "different", "not sent"),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert_eq!(store.host_conversation_history().unwrap().len(), 1);
    }
}
