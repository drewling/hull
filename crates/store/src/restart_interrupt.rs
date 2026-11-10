use super::{
    AttemptId, CommandId, Message, RunId, RunState, StoreError, load_run, parse_id, runs::end_run,
    transcript::insert_transcript,
};
use hull_core::{ContentBlock, MessageId, Role, ToolCallId, ToolOutcome, ToolResult};
use rusqlite::Transaction;

const INTERRUPTED_RESULT: &str =
    "Interrupted by app restart; outcome unknown. Inspect state before retrying.";

/// Marks every run that was still running when the app stopped as interrupted, so nothing in
/// the database claims to be live. Each tool call without a result gets a synthetic one, which
/// keeps the next provider request well formed and means the tool is never run again unasked.
pub(crate) fn interrupt_unfinished(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let running = {
        let mut statement = transaction.prepare("SELECT id FROM runs WHERE state='running'")?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for run_text in running {
        interrupt_run(transaction, parse_id::<RunId>(&run_text)?)?;
    }
    transaction.execute(
        "UPDATE project_mutation_rounds SET state='unavailable'
          WHERE id IN (SELECT round_id FROM project_mutation_snapshots WHERE state='pending')",
        [],
    )?;
    transaction.execute(
        "DELETE FROM project_mutation_snapshots WHERE state='pending'",
        [],
    )?;
    Ok(())
}

fn interrupt_run(transaction: &Transaction<'_>, run: RunId) -> Result<(), StoreError> {
    let record = load_run(transaction, run)?;
    append_missing_tool_results(transaction, &record.context, record.attempt)?;
    end_run(
        transaction,
        CommandId::new(),
        &record.context,
        RunState::Interrupted,
        None,
    )?;
    Ok(())
}

fn append_missing_tool_results(
    transaction: &Transaction<'_>,
    context: &hull_core::RunContext,
    attempt: AttemptId,
) -> Result<(), StoreError> {
    let mut statement = transaction
        .prepare("SELECT message_json FROM transcripts WHERE run_id=?1 ORDER BY sequence")?;
    let messages = statement
        .query_map([context.run.to_string()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut unmatched: Vec<ToolCallId> = Vec::new();
    for json in messages {
        let message: Message = serde_json::from_str(&json)?;
        for block in message.content() {
            match block {
                ContentBlock::ToolCall(call) => unmatched.push(call.id()),
                ContentBlock::ToolResult(result) => unmatched.retain(|id| *id != result.call_id()),
                _ => {}
            }
        }
    }
    if unmatched.is_empty() {
        return Ok(());
    }
    for call in unmatched {
        let result = ContentBlock::ToolResult(ToolResult::new(
            call,
            ToolOutcome::Error {
                code: "interrupted".to_owned(),
                message: INTERRUPTED_RESULT.to_owned(),
            },
        ));
        insert_transcript(
            transaction,
            context,
            attempt,
            Message::new(MessageId::new(), Role::Tool, vec![result]),
        )?;
    }
    Ok(())
}
