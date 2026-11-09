use crate::{Store, StoreError};
use hull_core::CommandId;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub const MAX_HOST_CONVERSATION_TEXT_BYTES: usize = 64 * 1024;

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
    /// Returns an error if Store access or the recovery update fails.
    pub fn recover_pending_host_conversation_turns(&self) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE host_conversation_turns SET state='uncertain' WHERE state='pending'",
                [],
            )?;
            Ok(())
        })
    }

    /// Persists a new host conversation turn before provider dispatch. This does not look up or
    /// return an existing turn and does not provide replay semantics.
    ///
    /// # Errors
    /// Rejects invalid text or propagates Store/SQL failure.
    pub fn begin_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: &str,
    ) -> Result<HostConversationTurn, StoreError> {
        let user_text = validate_text(user_text)?;
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO host_conversation_turns
                    (command_id,user_text,state,created_at)
                 VALUES (?1,?2,'pending',?3)",
                params![
                    command_id.to_string(),
                    user_text,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            Ok(HostConversationTurn {
                command_id,
                user_text,
                assistant_text: None,
                state: HostConversationTurnState::Pending,
                failure: None,
            })
        })
    }

    /// Records the durable failure for a submission that was not admitted. This method never
    /// changes the saved draft and never dispatches provider work.
    ///
    /// # Errors
    /// Rejects invalid text or propagates Store/SQL failure.
    pub fn record_unadmitted_host_conversation_turn(
        &self,
        command_id: CommandId,
        user_text: &str,
        failure: &str,
    ) -> Result<HostConversationTurn, StoreError> {
        let user_text = validate_text(user_text)?;
        let failure = validate_text(failure)?;
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO host_conversation_turns
                    (command_id,user_text,state,failure,created_at)
                 VALUES (?1,?2,'failed',?3,?4)",
                params![
                    command_id.to_string(),
                    user_text,
                    failure,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            Ok(HostConversationTurn {
                command_id,
                user_text,
                assistant_text: None,
                state: HostConversationTurnState::Failed,
                failure: Some(failure),
            })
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
            let Some(prior) = load_turn(&transaction, command_id)? else {
                return Err(StoreError::InvalidTransition);
            };
            match prior.state {
                HostConversationTurnState::Pending => {
                    transaction.execute(
                        "UPDATE host_conversation_turns
                            SET assistant_text=?2,state='completed'
                          WHERE command_id=?1 AND state='pending'",
                        params![command_id.to_string(), assistant_text],
                    )?;
                }
                HostConversationTurnState::Completed
                    if prior.assistant_text.as_deref() == Some(assistant_text.as_str()) => {}
                _ => return Err(StoreError::InvalidTransition),
            }
            transaction.commit()?;
            Ok(HostConversationTurn {
                command_id,
                user_text: prior.user_text,
                assistant_text: Some(assistant_text),
                state: HostConversationTurnState::Completed,
                failure: prior.failure,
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
            let Some(prior) = load_turn(&transaction, command_id)? else {
                return Err(StoreError::InvalidTransition);
            };
            match prior.state {
                HostConversationTurnState::Pending => {
                    transaction.execute(
                        "UPDATE host_conversation_turns SET state='failed',failure=?2
                          WHERE command_id=?1 AND state='pending'",
                        params![command_id.to_string(), failure],
                    )?;
                }
                HostConversationTurnState::Failed
                    if prior.failure.as_deref() == Some(failure.as_str()) => {}
                _ => return Err(StoreError::InvalidTransition),
            }
            transaction.commit()?;
            Ok(HostConversationTurn {
                command_id,
                user_text: prior.user_text,
                assistant_text: prior.assistant_text,
                state: HostConversationTurnState::Failed,
                failure: Some(failure),
            })
        })
    }

    /// Marks a pending provider turn uncertain and returns its persisted state.
    ///
    /// # Errors
    /// Returns an error if Store access or the update fails, or the turn does not exist.
    pub fn mark_host_conversation_turn_uncertain(
        &self,
        command_id: CommandId,
    ) -> Result<HostConversationTurn, StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE host_conversation_turns SET state='uncertain'
                  WHERE command_id=?1 AND state='pending'",
                [command_id.to_string()],
            )?;
            load_turn(connection, command_id)?.ok_or(StoreError::InvalidTransition)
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

fn load_turn(
    connection: &Connection,
    command_id: CommandId,
) -> Result<Option<HostConversationTurn>, StoreError> {
    let prior: Option<(String, Option<String>, String, Option<String>)> = connection
        .query_row(
            "SELECT user_text,assistant_text,state,failure
                   FROM host_conversation_turns WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    prior
        .map(|(user_text, assistant_text, state, failure)| {
            Ok(HostConversationTurn {
                command_id,
                user_text,
                assistant_text,
                state: parse_state(&state)?,
                failure,
            })
        })
        .transpose()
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
    fn admitted_turn_reopens_and_pending_turn_becomes_uncertain() {
        let directory = tempfile::tempdir().expect("temporary Store directory");
        let path = directory.path().join("host.sqlite3");
        let command_id = CommandId::new();

        let store = Store::open(&path).expect("open Store");
        let admitted = store
            .begin_host_conversation_turn(command_id, "  Hello Hull  ")
            .expect("admit host turn");
        assert_eq!(admitted.user_text, "Hello Hull");
        assert_eq!(admitted.state, HostConversationTurnState::Pending);
        store
            .complete_host_conversation_turn(command_id, "Hello!")
            .expect("complete host turn");
        let interrupted_command = CommandId::new();
        store
            .begin_host_conversation_turn(interrupted_command, "Interrupted")
            .expect("admit interrupted turn");
        drop(store);

        let reopened = Store::open(&path).expect("reopen Store");
        reopened.recover_pending_host_conversation_turns().unwrap();
        let history = reopened.host_conversation_history().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].command_id, command_id);
        assert_eq!(history[0].state, HostConversationTurnState::Completed);
        assert_eq!(history[0].assistant_text.as_deref(), Some("Hello!"));
        assert_eq!(history[1].command_id, interrupted_command);
        assert_eq!(history[1].state, HostConversationTurnState::Uncertain);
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

        let inserted = store
            .record_unadmitted_host_conversation_turn(
                command_id,
                "  submitted text  ",
                "The request was not sent.",
            )
            .expect("record recovery failure");
        assert_eq!(inserted.user_text, "submitted text");
        assert_eq!(inserted.state, HostConversationTurnState::Failed);
        assert_eq!(
            inserted.failure.as_deref(),
            Some("The request was not sent.")
        );
        drop(store);
        let store = Store::open(&path).expect("reopen Store");
        assert_eq!(store.host_conversation_history().unwrap(), vec![inserted]);
        assert_eq!(
            store.host_conversation_draft().unwrap(),
            HostConversationDraft {
                revision: 8,
                text: "newer draft".into(),
            }
        );
    }
}
