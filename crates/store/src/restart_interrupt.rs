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
        let run = load_run(transaction, parse_id::<RunId>(&run_text)?)?;
        end_run(transaction, &run.context, RunState::Interrupted, None)?;
        // The app stopped some time ago, so the run ended with the last thing it recorded.
        transaction.execute(
            "UPDATE runs SET ended_at=MAX(started_at,
                COALESCE((SELECT MAX(created_at) FROM transcripts WHERE run_id=?1),''),
                COALESCE((SELECT MAX(at) FROM usage WHERE run_id=?1),'')) WHERE id=?1",
            [&run_text],
        )?;
    }
    // Shell workers never survive the process, so a reservation still waiting on one is over.
    // Saved results are kept and still wake their seat.
    crate::wake_commands::stop_shell_completion_wake(transaction, None)?;
    // Repair older databases with the same rule, settling children before their requesters, and
    // release what joined a turn whose result can no longer come.
    let pending = {
        let mut statement = transaction.prepare(
            "SELECT id FROM tasks WHERE (state='pending' AND blocked_reason IS NULL)
                 OR id IN (SELECT runs.task_id FROM pending_messages JOIN runs ON runs.id=claimed_run)
             ORDER BY rowid DESC",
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
