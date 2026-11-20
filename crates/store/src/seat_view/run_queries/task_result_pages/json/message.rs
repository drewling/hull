use super::reader::{JsonReader, JsonString};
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
    fn from_span(text: &JsonString, after_block_offset: u64) -> Self {
        Self {
            raw_offset: text.raw_start,
            string_end: text.raw_end,
            after_block_offset,
            in_text_string: true,
        }
    }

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

struct ContentValue {
    text_count: u64,
    text_is_string: bool,
    text: Option<JsonString>,
}

struct ContentBlock {
    kind: String,
    value: ContentValue,
}

pub(super) fn parse_role(role: &str) -> Result<Role, StoreError> {
    match role {
        "system" => Ok(Role::System),
        "hook_note" => Ok(Role::HookNote),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_content_block(reader: &mut JsonReader<'_>) -> Result<ContentBlock, StoreError> {
    reader.expect(b'{')?;
    reader.skip_whitespace()?;
    let mut kind = None;
    let mut value = None;
    let mut type_seen = false;
    let mut value_seen = false;
    if reader.consume_if(b'}')? {
        return Err(StoreError::MalformedRecord);
    }
    loop {
        let key = read_key(reader)?;
        reader.expect(b':')?;
        match key.as_deref() {
            Some("type") => {
                if type_seen {
                    return Err(StoreError::MalformedRecord);
                }
                type_seen = true;
                kind = Some(read_captured_string(reader)?);
            }
            Some("value") => {
                if value_seen {
                    return Err(StoreError::MalformedRecord);
                }
                value_seen = true;
                value = Some(parse_content_value(reader)?);
            }
            _ => reader.skip_value(0)?,
        }
        if object_member_done(reader)? {
            break;
        }
    }
    let kind = kind.ok_or(StoreError::MalformedRecord)?;
    let value = value.ok_or(StoreError::MalformedRecord)?;
    if !matches!(
        kind.as_str(),
        "text" | "image" | "tool_call" | "tool_result"
    ) {
        return Err(StoreError::MalformedRecord);
    }
    if kind == "text" && (value.text_count != 1 || !value.text_is_string) {
        return Err(StoreError::MalformedRecord);
    }
    Ok(ContentBlock { kind, value })
}

fn parse_content_value(reader: &mut JsonReader<'_>) -> Result<ContentValue, StoreError> {
    reader.expect(b'{')?;
    reader.skip_whitespace()?;
    let mut text_count = 0_u64;
    let mut text_is_string = false;
    let mut text = None;
    if reader.consume_if(b'}')? {
        return Ok(ContentValue {
            text_count,
            text_is_string,
            text,
        });
    }
    loop {
        let key = read_key(reader)?;
        reader.expect(b':')?;
        if key.as_deref() == Some("text") {
            text_count = text_count.checked_add(1).ok_or(StoreError::LimitExceeded)?;
            reader.skip_whitespace()?;
            if reader.peek_byte()? == Some(b'"') {
                let parsed = reader.read_string(0)?;
                if text_count == 1 {
                    text_is_string = true;
                    text = Some(parsed);
                }
            } else {
                reader.skip_value(0)?;
                text_is_string = false;
            }
        } else {
            reader.skip_value(0)?;
        }
        if object_member_done(reader)? {
            break;
        }
    }
    Ok(ContentValue {
        text_count,
        text_is_string,
        text,
    })
}

fn read_key(reader: &mut JsonReader<'_>) -> Result<Option<String>, StoreError> {
    Ok(reader.read_string(64)?.captured)
}

fn read_captured_string(reader: &mut JsonReader<'_>) -> Result<String, StoreError> {
    reader
        .read_string(64)?
        .captured
        .ok_or(StoreError::MalformedRecord)
}

fn object_member_done(reader: &mut JsonReader<'_>) -> Result<bool, StoreError> {
    reader.skip_whitespace()?;
    if reader.consume_if(b'}')? {
        return Ok(true);
    }
    reader.expect(b',')?;
    reader.skip_whitespace()?;
    if reader.peek_byte()? == Some(b'}') {
        return Err(StoreError::MalformedRecord);
    }
    Ok(false)
}

pub(crate) fn task_text_chunk(
    transaction: &Transaction<'_>,
    row_id: i64,
    serialized_length: u64,
    mut cursor: TaskTextStreamCursor,
    max_bytes: usize,
) -> Result<(String, Option<TaskTextStreamCursor>), StoreError> {
    if max_bytes == 0 || !cursor.is_valid(serialized_length) {
        return Err(StoreError::InvalidTranscriptCursor);
    }
    let mut text = String::with_capacity(max_bytes);
    while text.len() < max_bytes {
        if !cursor.in_text_string {
            let Some(next) =
                find_next_text_cursor(transaction, row_id, serialized_length, cursor.raw_offset)?
            else {
                return Ok((text, None));
            };
            cursor = next;
        }
        let remaining = max_bytes - text.len();
        let mut reader =
            JsonReader::open(transaction, row_id, serialized_length, cursor.raw_offset)?;
        let chunk = reader.read_text_chunk(cursor.string_end, remaining)?;
        if chunk.is_empty() && cursor.raw_offset < cursor.string_end {
            if text.is_empty() {
                return Err(StoreError::MalformedRecord);
            }
            break;
        }
        cursor.raw_offset = reader.position();
        text.push_str(&chunk);
        if cursor.raw_offset == cursor.string_end {
            cursor = cursor.after_text();
        }
    }
    Ok((text, Some(cursor)))
}

fn find_next_text_cursor(
    transaction: &Transaction<'_>,
    row_id: i64,
    serialized_length: u64,
    after_block_offset: u64,
) -> Result<Option<TaskTextStreamCursor>, StoreError> {
    let mut reader = JsonReader::open(transaction, row_id, serialized_length, after_block_offset)?;
    reader.skip_whitespace()?;
    if reader.consume_if(b']')? {
        return Ok(None);
    }
    reader.expect(b',')?;
    loop {
        let block = parse_content_block(&mut reader)?;
        if block.kind == "text" {
            let text = block.value.text.ok_or(StoreError::MalformedRecord)?;
            if text.byte_length > 0 {
                return Ok(Some(TaskTextStreamCursor::from_span(
                    &text,
                    reader.position(),
                )));
            }
        }
        reader.skip_whitespace()?;
        if reader.consume_if(b']')? {
            return Ok(None);
        }
        reader.expect(b',')?;
    }
}
