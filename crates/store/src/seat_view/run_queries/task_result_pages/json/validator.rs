use super::{
    message::{TaskMessageMetadata, TaskTextStreamCursor, parse_role},
    reader::{JSON_DEPTH_LIMIT, JsonReader},
};
use crate::{StoreError, parse_id};
use hull_core::{MessageId, Role};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};

const ROOT_ID: u8 = 1 << 0;
const ROOT_ROLE: u8 = 1 << 1;
const ROOT_CONTENT: u8 = 1 << 2;
const ROOT_SENDER: u8 = 1 << 3;
const ROOT_DISPLAY: u8 = 1 << 4;
const ROOT_COVERED: u8 = 1 << 5;
const BLOCK_TYPE: u8 = 1 << 0;
const BLOCK_VALUE: u8 = 1 << 1;
const STATE_VERSION: u8 = 2;
const STRING_CAPTURE_BYTES: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskMessageValidation {
    version: u8,
    expected_message: MessageId,
    offset: u64,
    frames: Vec<Frame>,
    pending: Option<PendingToken>,
    metadata: Option<TaskMessageMetadata>,
    pub(crate) searching_content: bool,
    found_text: Option<TaskTextStreamCursor>,
    content_complete: bool,
    pub(crate) search_text_length: Option<u64>,
    pub(crate) search_text_offset: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TaskMessageMetadataProgress {
    Incomplete(TaskMessageValidation),
    Complete(TaskMessageMetadata),
    TextFound(TaskTextStreamCursor),
    End,
}

pub(crate) enum TaskMessageValidationResult {
    Complete(TaskMessageMetadata),
    TextFound(TaskTextStreamCursor),
    End,
}

#[derive(Clone, Copy)]
pub(crate) struct TaskMessageValidationSource {
    pub(crate) row_id: i64,
    pub(crate) message: MessageId,
    pub(crate) serialized_length: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    Object(ObjectFrame),
    Array(ArrayFrame),
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ObjectFrame {
    context: ObjectContext,
    state: ObjectState,
    key: Option<String>,
    seen: u8,
    message: Option<MessageId>,
    role: Option<Role>,
    content: Option<ContentSummary>,
    kind: Option<String>,
    value: Option<ValueSummary>,
    text_count: u64,
    text_is_string: bool,
    text: Option<TextSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ArrayFrame {
    context: ArrayContext,
    state: ArrayState,
    text_length: u64,
    has_non_whitespace: bool,
    first_text: Option<TaskTextStreamCursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ObjectContext {
    Message,
    ContentBlock,
    ContentValue,
    Generic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ArrayContext {
    Content,
    Generic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ObjectState {
    KeyOrEnd,
    Key,
    Colon,
    Value,
    Separator,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ArrayState {
    ValueOrEnd,
    Value,
    Separator,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "token", rename_all = "snake_case", deny_unknown_fields)]
enum PendingToken {
    String(StringProgress),
    Literal { kind: LiteralKind, index: u8 },
    Number { state: NumberState },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StringProgress {
    target: StringTarget,
    raw_start: u64,
    byte_length: u64,
    has_non_whitespace: bool,
    captured: Option<String>,
    capture_limit: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StringTarget {
    Key,
    MessageId,
    MessageRole,
    ContentType,
    ContentText,
    GenericValue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum LiteralKind {
    True,
    False,
    Null,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum NumberState {
    Minus,
    Zero,
    Integer,
    DecimalPoint,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ValueContext {
    MessageId,
    MessageRole,
    MessageContent,
    ContentItem,
    ContentType,
    ContentValue,
    ContentText,
    Generic,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextSummary {
    raw_start: u64,
    raw_end: u64,
    byte_length: u64,
    has_non_whitespace: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ValueSummary {
    text_count: u64,
    text_is_string: bool,
    text: Option<TextSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ContentSummary {
    text_length: u64,
    has_non_whitespace: bool,
    first_text: Option<TaskTextStreamCursor>,
}

struct StringResult {
    captured: Option<String>,
    summary: TextSummary,
}

enum ClosedFrame {
    ContentArray(ContentSummary),
    ContentBlock { kind: String, value: ValueSummary },
    ContentValue(ValueSummary),
    Generic,
}

mod parser;

pub(crate) fn task_message_metadata_page(
    transaction: &Transaction<'_>,
    source: TaskMessageValidationSource,
    mut state: TaskMessageValidation,
    byte_budget: usize,
) -> Result<TaskMessageMetadataProgress, StoreError> {
    if state.expected_message != source.message || state.offset > source.serialized_length {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    let mut reader = JsonReader::open(
        transaction,
        source.row_id,
        source.serialized_length,
        state.offset,
    )?;
    match state.advance(&mut reader, byte_budget)? {
        Some(TaskMessageValidationResult::Complete(metadata)) => {
            Ok(TaskMessageMetadataProgress::Complete(metadata))
        }
        Some(TaskMessageValidationResult::TextFound(cursor)) => {
            Ok(TaskMessageMetadataProgress::TextFound(cursor))
        }
        Some(TaskMessageValidationResult::End) => Ok(TaskMessageMetadataProgress::End),
        None => {
            state.offset = reader.position();
            Ok(TaskMessageMetadataProgress::Incomplete(state))
        }
    }
}
