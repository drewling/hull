use super::reader::JsonReader;
use crate::StoreError;
use hull_core::Role;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub(crate) struct TaskTextStreamCursor {
    pub(crate) raw_offset: u64,
    pub(crate) string_end: u64,
    pub(crate) after_block_offset: u64,
    pub(crate) in_text_string: bool,
}

impl TaskTextStreamCursor {
    pub(crate) fn after_text(&self) -> Self {
        Self {
            raw_offset: self.after_block_offset,
            string_end: 0,
            after_block_offset: 0,
            in_text_string: false,
        }
    }

    pub(crate) fn is_valid(&self, serialized_length: u64) -> bool {
        if self.in_text_string {
            self.raw_offset < self.string_end
                && self.string_end < self.after_block_offset
                && self.after_block_offset <= serialized_length
        } else {
            self.string_end == 0
                && self.after_block_offset == 0
                && self.raw_offset <= serialized_length
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskMessageMetadata {
    pub(crate) role: Role,
    pub(crate) text_length: u64,
    pub(crate) has_non_whitespace: bool,
    pub(crate) first_text: Option<TaskTextStreamCursor>,
}

pub(super) fn parse_role(role: &str) -> Result<Role, StoreError> {
    match role {
        "system" => Ok(Role::System),
        "hook_note" => Ok(Role::HookNote),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

pub(crate) fn task_text_chunk(
    transaction: &Transaction<'_>,
    row_id: i64,
    serialized_length: u64,
    mut cursor: TaskTextStreamCursor,
    max_bytes: usize,
) -> Result<(String, TaskTextStreamCursor), StoreError> {
    if max_bytes == 0 || !cursor.in_text_string || !cursor.is_valid(serialized_length) {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let mut reader = JsonReader::open(transaction, row_id, serialized_length, cursor.raw_offset)?;
    let text = reader.read_text_chunk(cursor.string_end, max_bytes)?;
    if text.is_empty() && cursor.raw_offset < cursor.string_end {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    cursor.raw_offset = reader.position();
    if cursor.raw_offset == cursor.string_end {
        cursor = cursor.after_text();
    }
    Ok((text, cursor))
}
