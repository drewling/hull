//! The record of each command a seat left running to wake it: a `commands` row. It holds its
//! request open while running; its result is then an ordinary `pending_messages` row.
use crate::pending_messages::insert_continuation;
use crate::{Store, StoreError, parse_id};
use hull_core::{Message, MessageId, ProjectId, RunId, RunState, SeatId, TaskId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

/// Whether the command aliased `$command` still owes its result: it is running, or its result is
/// waiting to be read.
macro_rules! owed {
    ($command:literal) => {
        concat!(
            "(",
            $command,
            ".running OR EXISTS(SELECT 1 FROM pending_messages WHERE id=",
            $command,
            ".message_id AND claimed_run IS NULL))"
        )
    };
}

impl Store {
    /// Records a command before its result can arrive, holding `task` open until it does.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn reserve_command(
        &self,
        task: Option<TaskId>,
        run: RunId,
        command: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO commands(id,run_id,task_id) VALUES(?1,?2,?3)",
                params![command, run.to_string(), task.map(|id| id.to_string())],
            )?;
            Ok(())
        })
    }

    /// Saves the results of one run's finished commands and queues each for its seat. `context`
    /// holds every result. Returns the commands saved for delivery.
    ///
    /// # Errors
    /// Rolls back the whole batch if a write failed.
    pub fn finish_commands(
        &self,
        seat: SeatId,
        source_run: RunId,
        commands: &[String],
        context: &str,
    ) -> Result<Vec<String>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let source = crate::runs::load_run(&transaction, source_run)?;
            // A turn that was stopped or interrupted never resumes.
            let resumes = !matches!(source.state, RunState::Cancelled | RunState::Interrupted);
            let mut saved = Vec::new();
            for command in commands {
                let reserved: Option<(bool, Option<String>)> = transaction
                    .query_row(
                        "SELECT running,task_id FROM commands WHERE id=?1",
                        [command],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let Some((running, task)) = reserved else {
                    continue;
                };
                let result = only_result(context, command)?;
                let message = if running && resumes {
                    let task = task
                        .as_deref()
                        .map(parse_id)
                        .transpose()?
                        .or_else(|| source.context.task());
                    let id = MessageId::new();
                    insert_continuation(
                        &transaction,
                        (id, seat, task),
                        &result,
                        (Some(source_run), None),
                    )?;
                    saved.push(command.clone());
                    Some(id)
                } else {
                    None
                };
                // A stopped command's outcome is kept for the chat only.
                transaction.execute(
                    "UPDATE commands SET running=0,result=COALESCE(result,?2),
                         message_id=COALESCE(message_id,?3) WHERE id=?1",
                    params![command, result, message.map(|id| id.to_string())],
                )?;
            }
            transaction.commit()?;
            Ok(saved)
        })
    }

    /// Stops a command from delivering its result: it was read, cancelled or can no longer report.
    /// This is idempotent because cancellation and shutdown may observe the same worker.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub fn stop_command(&self, command: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute("UPDATE commands SET running=0 WHERE id=?1", [command])?;
            transaction.execute(
                "DELETE FROM pending_messages WHERE claimed_run IS NULL
                     AND id=(SELECT message_id FROM commands WHERE id=?1)",
                [command],
            )?;
            let task: Option<String> = transaction
                .query_row(
                    "SELECT task_id FROM commands WHERE id=?1",
                    [command],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            if let Some(task) = task {
                // A request only the stopped command held was not answered by the turn that
                // left it running.
                transaction.execute(
                    concat!(
                        "UPDATE tasks SET status='stopped' WHERE id=?1 AND status='waiting'
                             AND NOT ",
                        crate::requests::held!("tasks.id")
                    ),
                    [&task],
                )?;
                crate::runs::close_ended_task(&transaction, parse_id(&task)?)?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Whether the command owes its result to a teammate's request that only its own delivery can
    /// answer, so `run` reading or cancelling the command leaves it.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn command_answers_another(&self, command: &str, run: RunId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                concat!(
                    "SELECT EXISTS(SELECT 1 FROM commands c JOIN tasks request ON request.id=c.task_id
                     WHERE c.id=?1 AND c.run_id<>?2 AND request.status IN ('waiting','working')
                         AND ",
                    owed!("c"),
                    ")"
                ),
                params![command, run.to_string()],
                |row| row.get(0),
            )?)
        })
    }

    /// The task a command serves: its own while it owes a result, else its run's.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub fn command_task(&self, command: &str, run: RunId) -> Result<Option<TaskId>, StoreError> {
        self.with_connection(|connection| {
            let task: Option<String> = connection
                .query_row(
                    concat!(
                        "SELECT CASE WHEN c.id IS NULL THEN run.task_id ELSE c.task_id END
                         FROM runs run LEFT JOIN commands c ON c.id=?1 AND ",
                        owed!("c"),
                        " WHERE run.id=?2"
                    ),
                    params![command, run.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            task.as_deref().map(parse_id).transpose()
        })
    }
}

/// Stops tracking the commands still running, of `source_run` or of every run, and returns their
/// tasks. After a quit each seat is told, so it does not wait: the note goes after its latest turn,
/// where neither later turns nor a summary hide it.
pub(crate) fn stop_running_commands(
    transaction: &Transaction<'_>,
    source_run: Option<RunId>,
    quit: bool,
) -> Result<Vec<TaskId>, StoreError> {
    let running = {
        let mut statement = transaction.prepare(
            "SELECT c.id,c.task_id,
                    (SELECT id FROM runs WHERE seat_id=source.seat_id
                        AND project_id IS source.project_id ORDER BY rowid DESC LIMIT 1)
             FROM commands c JOIN runs source ON source.id=c.run_id
             WHERE c.running AND (?1 IS NULL OR c.run_id=?1) ORDER BY c.rowid",
        )?;
        let rows = statement.query_map([source_run.map(|id| id.to_string())], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut tasks = Vec::new();
    for (command, task, latest) in running {
        if quit {
            let record = crate::runs::load_run(transaction, parse_id::<RunId>(&latest)?)?;
            crate::transcript::insert_transcript(
                transaction,
                &record.context,
                record.attempt,
                &Message::command_stopped_by_quit(MessageId::new(), &command),
            )?;
        }
        transaction.execute("UPDATE commands SET running=0 WHERE id=?1", [command])?;
        if let Some(task) = task {
            tasks.push(parse_id(&task)?);
        }
    }
    Ok(tasks)
}

/// `context` with only the result of `command`.
fn only_result(context: &str, command: &str) -> Result<String, StoreError> {
    let mut context: serde_json::Value = serde_json::from_str(context)?;
    if let Some(results) = context
        .get_mut("results")
        .and_then(serde_json::Value::as_array_mut)
    {
        results.retain(|result| result["result"]["task_id"].as_str() == Some(command));
    }
    Ok(context.to_string())
}

/// Stops every command a project's seats, or one seat, left running. Returns how many.
pub(crate) fn stop_seat_commands(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: Option<SeatId>,
) -> Result<usize, StoreError> {
    Ok(transaction.execute(
        "UPDATE commands SET running=0 WHERE running AND run_id IN (SELECT id FROM runs
             WHERE project_id=?1 AND (?2 IS NULL OR seat_id=?2))",
        params![project.to_string(), seat.map(|id| id.to_string())],
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{begin_run, open_store};
    use hull_core::{AttemptId, RunTarget};

    /// A Store whose running Hull run has left each command running.
    fn host_run_with(commands: &[&str]) -> (tempfile::TempDir, Store, RunId) {
        let (directory, store) = open_store();
        let run = begin_run(&store, RunTarget::Host, SeatId::HULL_LEAD);
        for command in commands {
            store.reserve_command(None, run, command).unwrap();
        }
        (directory, store, run)
    }

    fn finish(store: &Store, run: RunId, commands: &[&str]) -> Vec<String> {
        let results: Vec<_> = commands
            .iter()
            .map(|command| serde_json::json!({"result": {"task_id": command}}))
            .collect();
        let context = serde_json::json!({"kind": "shell_completion", "results": results});
        let commands: Vec<String> = commands.iter().map(|&command| command.into()).collect();
        store
            .finish_commands(SeatId::HULL_LEAD, run, &commands, &context.to_string())
            .unwrap()
    }

    fn end(store: &Store, run: RunId, state: RunState) {
        store
            .finish_run(run, state, SeatId::HULL_LEAD, None)
            .unwrap();
    }

    #[test]
    fn each_command_still_wanted_queues_its_own_result_once() {
        let (_directory, store, run) = host_run_with(&["a", "b"]);
        store.stop_command("b").unwrap();
        assert_eq!(finish(&store, run, &["a", "b"]), ["a"]);
        assert!(finish(&store, run, &["a"]).iter().all(|id| id == "a"));
        assert!(
            store.ready_continuations().unwrap().is_empty(),
            "the running turn reads it, not a new one"
        );
        assert!(
            store
                .shell_activity(None, run)
                .unwrap()
                .iter()
                .any(|(task, outcome)| task == "b" && outcome.is_some()),
            "the chat still learns how a stopped command ended"
        );
        end(&store, run, RunState::Completed);
        let ready = store.ready_continuations().unwrap();
        assert_eq!(ready.len(), 1);
        store.stop_command("a").unwrap();
        assert!(store.ready_continuations().unwrap().is_empty());
    }

    #[test]
    fn a_result_its_run_read_comes_back_only_if_the_run_fails() {
        for (state, again) in [(RunState::Completed, 0), (RunState::Failed, 1)] {
            let (_directory, store, run) = host_run_with(&["a"]);
            finish(&store, run, &["a"]);
            let read = || store.claim_waiting_messages(run, AttemptId::FIRST).unwrap();
            assert_eq!(read().len(), 1);
            assert!(read().is_empty(), "read once");
            end(&store, run, state);
            assert_eq!(
                store.ready_continuations().unwrap().len(),
                again,
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_stopped_turn_drops_its_commands_and_a_quit_says_so() {
        for (state, notes) in [(RunState::Cancelled, 0), (RunState::Interrupted, 1)] {
            let (_directory, store, run) = host_run_with(&["task", "saved"]);
            finish(&store, run, &["saved"]);
            end(&store, run, state);
            assert!(store.ready_continuations().unwrap().is_empty());
            assert!(finish(&store, run, &["task"]).is_empty());
            let told = store
                .transcripts_for_run(run)
                .unwrap()
                .into_iter()
                .filter(|record| record.message.is_command_result())
                .count();
            assert_eq!(told, notes, "{state:?}");
        }
    }

    #[test]
    fn a_turn_that_read_sibling_results_leaves_none_to_start_another() {
        for state in [RunState::Failed, RunState::Cancelled, RunState::Interrupted] {
            let (_directory, store, run) = host_run_with(&["a", "b", "c"]);
            finish(&store, run, &["a", "b"]);
            end(&store, run, RunState::Completed);
            let first = store.ready_continuations().unwrap().remove(0);
            let next = RunId::new();
            store
                .admit_generate(
                    &crate::NewRun {
                        id: next,
                        target: RunTarget::Host,
                        seat: SeatId::HULL_LEAD,
                        route_id: "route".into(),
                        model: "model".into(),
                    },
                    crate::GenerateAdmissionOptions {
                        initial_user_turn: first.user_message.as_ref(),
                        pending_message: Some(&first),
                    },
                )
                .unwrap();
            assert_eq!(
                store
                    .claim_waiting_messages(next, AttemptId::FIRST)
                    .unwrap()
                    .len(),
                1
            );
            // `c` exits after the turn last looked: only a stop drops it unread.
            finish(&store, run, &["c"]);
            end(&store, next, state);
            assert_eq!(
                store.ready_continuations().unwrap().len(),
                usize::from(state == RunState::Failed),
                "{state:?}"
            );
        }
    }
}
