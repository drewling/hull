use super::{
    Actor, AggregateId, AttemptId, AttemptState, CommandId, DomainEvent, Message, RunId, RunState,
    StoreError, Timestamp, append_event, load_run_context, next_aggregate_version, parse_id,
    transcript::insert_transcript,
};
use hull_core::{ContentBlock, MessageId, Role, ToolCallId, ToolOutcome, ToolResult};
use rusqlite::{OptionalExtension, Transaction, params};

const INTERRUPTED_RESULT: &str =
    "Interrupted by app restart; outcome unknown. Inspect state before retrying.";

/// Marks every run that was still running when the app stopped as interrupted, so nothing in
/// the database claims to be live. Each tool call without a result gets a synthetic one, which
/// keeps the next provider request well formed and means the tool is never run again unasked.
pub(crate) fn interrupt_unfinished(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let running = {
        let mut statement = transaction
            .prepare("SELECT id FROM runs WHERE state='running' AND project_id IS NOT NULL")?;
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
    let context = load_run_context(transaction, run)?;
    let run_text = run.to_string();
    let last_attempt: Option<String> = transaction
        .query_row(
            "SELECT attempt_id FROM attempts WHERE run_id=?1 ORDER BY rowid DESC LIMIT 1",
            [&run_text],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(attempt) = &last_attempt {
        append_missing_tool_results(transaction, &context, parse_id(attempt)?)?;
    }

    let running_attempts = {
        let mut statement = transaction
            .prepare("SELECT attempt_id FROM attempts WHERE run_id=?1 AND state='running'")?;
        statement
            .query_map([&run_text], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for attempt_text in running_attempts {
        let attempt = parse_id::<AttemptId>(&attempt_text)?;
        transaction.execute(
            "UPDATE attempts SET state='interrupted' WHERE run_id=?1 AND attempt_id=?2",
            params![run_text, attempt_text],
        )?;
        append_event(
            transaction,
            &context.scope,
            AggregateId::Attempt(attempt),
            next_aggregate_version(transaction, "attempt", &attempt_text)?,
            CommandId::new(),
            Actor::Seat(context.owner),
            DomainEvent::AttemptTransitioned {
                run,
                attempt,
                state: AttemptState::Interrupted,
                failure_detail: None,
            },
        )?;
    }

    // The effects table goes away with the effect ledger; until then an open row would block
    // the next attempt, so it is settled as unknown.
    transaction.execute(
        "UPDATE effects SET state='settled',outcome_json=?2
          WHERE run_id=?1 AND state IN ('intent','dispatched','unknown')",
        params![
            run_text,
            serde_json::to_string(&hull_core::ToolOutcome::Unknown {
                reason: INTERRUPTED_RESULT.to_owned(),
            })?
        ],
    )?;
    transaction.execute(
        "UPDATE runs SET state='interrupted' WHERE id=?1",
        [&run_text],
    )?;
    super::routine::occurrence_run_transition(
        transaction,
        context.scope.project(),
        run,
        RunState::Interrupted,
        Timestamp::now(),
    )?;
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(run),
        next_aggregate_version(transaction, "run", &run_text)?,
        CommandId::new(),
        Actor::Seat(context.owner),
        DomainEvent::RunTransitioned {
            run,
            state: RunState::Interrupted,
        },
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
    let results = unmatched
        .into_iter()
        .map(|call| {
            ContentBlock::ToolResult(ToolResult::new(
                call,
                None,
                ToolOutcome::Error {
                    code: "interrupted".to_owned(),
                    message: INTERRUPTED_RESULT.to_owned(),
                },
            ))
        })
        .collect();
    insert_transcript(
        transaction,
        context,
        attempt,
        Message::new(MessageId::new(), Role::Tool, results),
    )
}
