use super::reader::{JsonReader, JsonString};
use crate::{StoreError, parse_id};
use hull_core::{MessageId, Role};
use rusqlite::Transaction;

const ROOT_ID: u8 = 1 << 0;
const ROOT_ROLE: u8 = 1 << 1;
const ROOT_CONTENT: u8 = 1 << 2;
const ROOT_SENDER: u8 = 1 << 3;
const ROOT_DISPLAY: u8 = 1 << 4;
const ROOT_COVERED: u8 = 1 << 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

#[derive(Clone, Copy)]
pub(crate) struct TaskMessageMetadata {
    pub(crate) role: Role,
    pub(crate) text_length: u64,
    pub(crate) has_non_whitespace: bool,
    pub(crate) first_text: Option<TaskTextStreamCursor>,
}

struct ContentMetadata {
    text_length: u64,
    has_non_whitespace: bool,
    first_text: Option<TaskTextStreamCursor>,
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

pub(crate) fn task_message_metadata(
    transaction: &Transaction<'_>,
    row_id: i64,
    message: MessageId,
    serialized_length: u64,
) -> Result<TaskMessageMetadata, StoreError> {
    let mut reader = JsonReader::open(transaction, row_id, serialized_length, 0)?;
    let metadata = parse_message(&mut reader, message)?;
    reader.finish()?;
    Ok(metadata)
}

fn parse_message(
    reader: &mut JsonReader<'_>,
    expected_message: MessageId,
) -> Result<TaskMessageMetadata, StoreError> {
    reader.expect(b'{')?;
    reader.skip_whitespace()?;
    if reader.consume_if(b'}')? {
        return Err(StoreError::MalformedRecord);
    }
    let mut seen = 0_u8;
    let mut id = None;
    let mut role = None;
    let mut content = None;
    loop {
        let key = read_key(reader)?;
        reader.expect(b':')?;
        match key.as_deref() {
            Some("id") => {
                mark_seen(&mut seen, ROOT_ID)?;
                let value = read_captured_string(reader)?;
                id = Some(parse_id::<MessageId>(&value)?);
            }
            Some("role") => {
                mark_seen(&mut seen, ROOT_ROLE)?;
                role = Some(parse_role(&read_captured_string(reader)?)?);
            }
            Some("content") => {
                mark_seen(&mut seen, ROOT_CONTENT)?;
                content = Some(parse_content_array(reader)?);
            }
            Some("sender_label") => {
                mark_seen(&mut seen, ROOT_SENDER)?;
                reader.skip_value(0)?;
            }
            Some("display_text") => {
                mark_seen(&mut seen, ROOT_DISPLAY)?;
                reader.skip_value(0)?;
            }
            Some("covered_up_to") => {
                mark_seen(&mut seen, ROOT_COVERED)?;
                reader.skip_value(0)?;
            }
            _ => reader.skip_value(0)?,
        }
        if object_member_done(reader)? {
            break;
        }
    }
    if id != Some(expected_message) {
        return Err(StoreError::MalformedRecord);
    }
    let role = role.ok_or(StoreError::MalformedRecord)?;
    let content = content.ok_or(StoreError::MalformedRecord)?;
    Ok(TaskMessageMetadata {
        role,
        text_length: content.text_length,
        has_non_whitespace: content.has_non_whitespace,
        first_text: content.first_text,
    })
}

fn parse_role(role: &str) -> Result<Role, StoreError> {
    match role {
        "system" => Ok(Role::System),
        "hook_note" => Ok(Role::HookNote),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_content_array(reader: &mut JsonReader<'_>) -> Result<ContentMetadata, StoreError> {
    reader.expect(b'[')?;
    reader.skip_whitespace()?;
    if reader.consume_if(b']')? {
        return Ok(ContentMetadata {
            text_length: 0,
            has_non_whitespace: false,
            first_text: None,
        });
    }
    let mut text_length = 0_u64;
    let mut has_non_whitespace = false;
    let mut first_text = None;
    loop {
        let block = parse_content_block(reader)?;
        if block.kind == "text" {
            let text = block.value.text.ok_or(StoreError::MalformedRecord)?;
            text_length = text_length
                .checked_add(text.byte_length)
                .ok_or(StoreError::LimitExceeded)?;
            has_non_whitespace |= text.has_non_whitespace;
            if first_text.is_none() && text.byte_length > 0 {
                first_text = Some(TaskTextStreamCursor::from_span(&text, reader.position()));
            }
        }
        if array_item_done(reader)? {
            return Ok(ContentMetadata {
                text_length,
                has_non_whitespace,
                first_text,
            });
        }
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

fn mark_seen(seen: &mut u8, bit: u8) -> Result<(), StoreError> {
    if *seen & bit != 0 {
        return Err(StoreError::MalformedRecord);
    }
    *seen |= bit;
    Ok(())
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

fn array_item_done(reader: &mut JsonReader<'_>) -> Result<bool, StoreError> {
    reader.skip_whitespace()?;
    if reader.consume_if(b']')? {
        return Ok(true);
    }
    reader.expect(b',')?;
    reader.skip_whitespace()?;
    if reader.peek_byte()? == Some(b']') {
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
