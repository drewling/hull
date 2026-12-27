use crate::{RunRecord, StoreError};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, SeatId, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

const TASK_RESULT_TEXT_PAGE_BYTES: usize = 8192;

/// Where the next page starts, `<run>:<byte offset>`. Access is checked again on every page, so
/// the cursor grants nothing; one that does not point into the latest run restarts at page one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskResultCursor(String);

#[derive(Clone, Debug)]
pub enum TaskResultPageRequest {
    Start,
    Continue(TaskResultCursor),
}

#[derive(Clone, Debug)]
pub enum TaskResultPage {
    Text {
        run: RunRecord,
        message: MessageId,
        text: String,
        next_cursor: Option<TaskResultCursor>,
    },
    NoResult {
        run: RunRecord,
    },
}

#[derive(Clone, Copy)]
pub(super) struct TaskResultIdentity {
    pub(super) caller_run: RunId,
    pub(super) caller_attempt: Option<AttemptId>,
    pub(super) caller_owner: SeatId,
    pub(super) project: ProjectId,
    pub(super) task: TaskId,
}

/// Stores the reply of a completed task run so result pages can read its text directly.
pub(crate) fn capture_final_reply(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<(), StoreError> {
    if let Some((message, text)) = newest_reply(transaction, run)? {
        transaction.execute(
            "INSERT INTO run_final_replies(run_id,message_id,text) VALUES(?1,?2,?3)",
            params![run.to_string(), message.to_string(), text],
        )?;
    }
    Ok(())
}

/// The newest non-blank assistant message the run saved, with its text blocks concatenated.
pub(crate) fn newest_reply(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<Option<(MessageId, String)>, StoreError> {
    let mut statement = transaction
        .prepare("SELECT message_json FROM transcripts WHERE run_id=?1 ORDER BY sequence DESC")?;
    let mut rows = statement.query([run.to_string()])?;
    while let Some(row) = rows.next()? {
        let message: Message = serde_json::from_str(&row.get::<_, String>(0)?)?;
        if let Some(text) = result_text(&message) {
            return Ok(Some((message.id(), text)));
        }
    }
    Ok(None)
}

fn result_text(message: &Message) -> Option<String> {
    if message.role() != Role::Assistant || message.is_side_reply() {
        return None;
    }
    let text: String = message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

/// Returns the page of the run's captured reply at the request's offset.
pub(super) fn task_result_page(
    transaction: &Transaction<'_>,
    run: RunRecord,
    request: TaskResultPageRequest,
) -> Result<TaskResultPage, StoreError> {
    let reply: Option<(i64, String, i64)> = if run.state == RunState::Completed {
        transaction
            .query_row(
                "SELECT rowid,message_id,octet_length(text) FROM run_final_replies WHERE run_id=?1",
                [run.context.run.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
    } else {
        None
    };
    let Some((row, message, length)) = reply else {
        return Ok(TaskResultPage::NoResult { run });
    };
    let length = u64::try_from(length)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    let offset = match request {
        TaskResultPageRequest::Start => None,
        TaskResultPageRequest::Continue(TaskResultCursor(cursor)) => cursor
            .split_once(':')
            .filter(|(named, _)| *named == run.context.run.to_string())
            .and_then(|(_, offset)| offset.parse::<u64>().ok())
            .filter(|offset| *offset < length),
    }
    .unwrap_or(0);
    let invalid = || StoreError::Read(crate::ReadErrorKind::InvalidCursor);
    let blob = transaction.blob_open(rusqlite::MAIN_DB, "run_final_replies", "text", row, true)?;
    let page_length = usize::try_from(length - offset)
        .map_or(TASK_RESULT_TEXT_PAGE_BYTES, |rest| {
            rest.min(TASK_RESULT_TEXT_PAGE_BYTES)
        });
    let mut bytes = vec![0; page_length];
    blob.read_at_exact(&mut bytes, usize::try_from(offset).map_err(|_| invalid())?)?;
    // A cursor Hull wrote never starts inside a character.
    if bytes.first().is_some_and(|byte| byte & 0xC0 == 0x80) {
        return Err(invalid());
    }
    // A text page never splits a character; the next page starts where this one ended.
    let (text, consumed) = crate::work_outcome::decode_text_page(&bytes, offset, length)?;
    let end = offset + consumed;
    let next_cursor =
        (end < length).then(|| TaskResultCursor(format!("{}:{end}", run.context.run)));
    Ok(TaskResultPage::Text {
        run,
        message: crate::parse_id(&message)?,
        text,
        next_cursor,
    })
}
