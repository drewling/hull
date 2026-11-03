//! Outcome schema statements, registered by the next additive schema migration.
use crate::StoreError;
use rusqlite::Transaction;

/// Applies only inside the schema registry's exclusive migration transaction.
/// Existing accepted work deliberately receives no inferred completion record.
/// The current-schema snapshot supersedes this one-time upgrade path.
#[allow(dead_code)]
pub(crate) fn apply(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    transaction.execute_batch(
        "CREATE TABLE work_outcomes(
             task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
             source_item_id TEXT NOT NULL REFERENCES queue_items(id),
             source_run_id TEXT NOT NULL REFERENCES runs(id),
             source_attempt_id TEXT NOT NULL,
             revision INTEGER NOT NULL CHECK(revision > 0),
             result TEXT NOT NULL,
             actor_json TEXT NOT NULL,
             declared_at TEXT NOT NULL,
             evidence_json TEXT NOT NULL,
             FOREIGN KEY(source_run_id,source_attempt_id)
                 REFERENCES attempts(run_id,attempt_id)
         );
         ALTER TABLE work_acceptances ADD COLUMN outcome_revision INTEGER
             CHECK(outcome_revision IS NULL OR outcome_revision > 0);",
    )?;
    Ok(())
}
