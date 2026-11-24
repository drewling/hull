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
    }
    Ok(())
}
