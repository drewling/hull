use super::{RunId, RunState, StoreError, load_run, parse_id, runs::end_run};
use rusqlite::Transaction;

/// Marks runs that were active when the app stopped as interrupted.
pub(crate) fn interrupt_unfinished(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let running = {
        let mut statement = transaction.prepare("SELECT id FROM runs WHERE state='running'")?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for run_text in running {
        let ended_at: Option<String> = transaction.query_row(
            "SELECT MAX(value) FROM (
                SELECT MAX(created_at) AS value FROM transcripts WHERE run_id=?1
                UNION ALL SELECT MAX(at) FROM usage WHERE run_id=?1
             )",
            [&run_text],
            |row| row.get(0),
        )?;
        let run = load_run(transaction, parse_id::<RunId>(&run_text)?)?;
        end_run(transaction, &run.context, RunState::Interrupted, None)?;
        // The app stopped some time ago, so the run ended with the last thing it recorded.
        transaction.execute(
            "UPDATE runs SET ended_at=MAX(started_at,
                COALESCE(?2,'')) WHERE id=?1",
            rusqlite::params![run_text, ended_at],
        )?;
    }
    // Hull no longer tracks pending shell commands. Saved results still reach their seat.
    for task in crate::background_commands::stop_running_commands(transaction, None, true)? {
        crate::runs::close_ended_task(transaction, task)?;
    }
    // Repair older databases with the same rule, settling children before their requesters.
    let pending = {
        let mut statement = transaction.prepare(
            "SELECT id FROM tasks WHERE state='pending' AND blocked_reason IS NULL ORDER BY rowid DESC",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for task in pending {
        crate::runs::close_ended_task(transaction, parse_id(&task)?)?;
    }
    Ok(())
}
