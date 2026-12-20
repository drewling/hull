use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ProjectId, Role, RunId, RunState, SeatId, TaskId, ToolCall, ToolOutcome,
};
use hull_store::{ChatHistoryCandidate, ChatHistoryPosition, ChatHistorySource, Store};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::json;

mod run_activity;

const PAGE_MATCHES: usize = 50;
const PAGE_RUNS: u32 = 20;
const FAILED_TOOLS_SHOWN: usize = 5;
const SCAN_RECORDS: u16 = 64;
const SCAN_BATCHES: u8 = 8;
const EXCERPT_CHARS: usize = 1_200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: Option<String>,
    seat_id: Option<SeatId>,
    run_id: Option<RunId>,
    cursor: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    position: ChatHistoryPosition,
    // A task input can hold multiple messages, and a message can have several text blocks.
    skip_blocks: usize,
}

pub(super) async fn search(
    runtime: &Runtime,
    project: Option<ProjectId>,
    call: &ToolCall,
) -> ToolOutcome {
    let Ok(request) = serde_json::from_value::<Search>(call.arguments().clone()) else {
        return super::invalid_tool_arguments();
    };
    let result = match (request.query, request.seat_id, request.run_id) {
        (None, None, Some(run)) => runtime
            .run_activity(project, run, request.cursor)
            .await
            .map(|page| json!(page)),
        (_, _, Some(_)) => {
            return super::tool_error(
                "invalid_tool_arguments",
                "Pass `run_id` alone (with its cursor) to read one run's actions.",
            );
        }
        (Some(query), seat, None) => runtime
            .search_chat_history(project, seat, query, request.cursor)
            .await
            .map(|page| json!(page)),
        (None, Some(seat), None) => runtime
            .recent_seat_activity(project, seat, request.cursor)
            .await
            .map(|page| json!(page)),
        (None, None, None) => {
            return super::tool_error(
                "invalid_tool_arguments",
                "Pass `query` to search text, `seat_id` alone for that seat's recent runs, or `run_id` alone for one run's actions.",
            );
        }
    };
    match result {
        Ok(page) => super::tool_success(page.to_string()),
        Err(error @ RuntimeError::InvalidChatHistoryQuery(_)) => {
            super::tool_error("invalid_tool_arguments", error.to_string())
        }
        Err(error) => super::tool_error(
            "search_failed",
            format!("Chat history could not be read: {error}"),
        ),
    }
}

pub(super) fn schema() -> hull_core::ToolSchema {
    super::schema(
        "search_chat_history",
        json!({
            "type": "object",
                "description": "Search past user and assistant chat text, including history cleared from context. Tool calls and tool results are excluded. A project run searches that project's seats; the Hull lead searches all seats. Case-insensitive plain-text match, newest first, at most 50 matches per page. Each call searches up to 512 history records to find matches. Pass next_cursor as cursor to continue when present. Long text is trimmed around the match. Pass seat_id without query for that seat's 20 most recent runs instead: each with its task, run, model, who asked, how its tool calls ended, and retry_of after a failure or interruption, or resumed_from and decision for an Inbox continuation. Pass run_id alone (from those listings) to read that run in order, 20 messages per page: visible text, each tool call's name and argument summary (typed values kept, long text trimmed, credential-named fields redacted) and each result's status, error and scalar fields such as offset, size, truncation or exit code. To read a tool result from your own run, pass run_id and its message sequence, and optionally offset (characters); repeat with next_offset. Pass next_cursor as cursor until it is null; the run must belong to the caller's scope.",
            "properties": {
                "sequence": {"type": "integer", "minimum": 0, "maximum": 2147483647},
                "offset": {"type": "integer", "minimum": 0, "maximum": 2147483647},
                "query": {"type": "string", "minLength": 1},
                "seat_id": {"type": "string"},
                "run_id": {"type": "string"},
                "cursor": {"type": "string", "minLength": 1}
            },
            "additionalProperties": false
        }),
    )
}

/// One run of a seat, summarized without its transcript.
#[derive(Serialize)]
pub struct SeatRun {
    pub run_id: RunId,
    pub task_id: Option<TaskId>,
    pub state: RunState,
    pub model: String,
    pub route: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// The seat that asked for the work; absent when the origin is unknown.
    pub sender: Option<SeatSender>,
    /// The earlier run of this task on this seat that this run continued.
    pub retry_of: Option<RunId>,
    pub resumed_from: Option<RunId>,
    pub decision: Option<String>,
    pub tool_calls: usize,
    pub tool_failures: usize,
    /// The first failed calls, by tool and error code.
    pub failed_tools: Vec<FailedTool>,
}

#[derive(Serialize)]
pub struct SeatSender {
    pub seat_id: SeatId,
    pub name: Option<String>,
}

#[derive(Serialize)]
pub struct FailedTool {
    pub tool: String,
    pub code: String,
}

/// A page of a seat's recent runs, newest first.
#[derive(Serialize)]
pub struct SeatActivityPage {
    pub runs: Vec<SeatRun>,
    pub next_cursor: Option<String>,
}

/// One saved chat message that contains the searched text.
#[derive(Serialize)]
pub struct ChatHistoryMatch {
    pub seat_id: SeatId,
    pub seat_name: String,
    pub project_id: Option<ProjectId>,
    pub run_id: RunId,
    pub role: Role,
    pub created_at: String,
    pub text: String,
    pub text_trimmed: bool,
}

/// A page of matches, newest first, and the cursor for the next page.
#[derive(Serialize)]
pub struct ChatHistoryPage {
    pub matches: Vec<ChatHistoryMatch>,
    pub next_cursor: Option<String>,
}

impl Runtime {
    /// Searches saved chat text, including cleared runs, newest first. `project` and `seat`
    /// narrow the chat; pass the returned cursor to continue.
    ///
    /// # Errors
    /// Returns `InvalidChatHistoryQuery` for an empty or oversized query or a bad cursor, and a
    /// Store error when saved history cannot be read.
    pub async fn search_chat_history(
        &self,
        project: Option<ProjectId>,
        seat: Option<SeatId>,
        query: String,
        cursor: Option<String>,
    ) -> Result<ChatHistoryPage, RuntimeError> {
        if query.is_empty() {
            return Err(RuntimeError::InvalidChatHistoryQuery(
                "the query is empty".to_owned(),
            ));
        }
        let cursor = cursor
            .as_deref()
            .map(serde_json::from_str::<Cursor>)
            .transpose()
            .map_err(|_| {
                RuntimeError::InvalidChatHistoryQuery("the cursor is not valid".to_owned())
            })?;
        let matcher = RegexBuilder::new(&regex::escape(&query))
            .case_insensitive(true)
            .build()
            .map_err(|error| RuntimeError::InvalidChatHistoryQuery(error.to_string()))?;
        crate::store_workers::call(
            &self.inner.store_workers,
            self.inner.store.clone(),
            move |store| search_page(&store, project, seat, &matcher, cursor),
        )
        .await
    }
}

impl Runtime {
    /// Lists a seat's recent runs, newest first. A project caller may only read its own
    /// project's seats; the Hull lead may read any seat.
    ///
    /// # Errors
    /// Returns `InvalidChatHistoryQuery` for a bad cursor or a seat outside the caller's
    /// project, and a Store error when saved history cannot be read.
    pub async fn recent_seat_activity(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        cursor: Option<String>,
    ) -> Result<SeatActivityPage, RuntimeError> {
        let before = cursor
            .as_deref()
            .map(str::parse::<i64>)
            .transpose()
            .map_err(|_| {
                RuntimeError::InvalidChatHistoryQuery("the cursor is not valid".to_owned())
            })?;
        crate::store_workers::call(
            &self.inner.store_workers,
            self.inner.store.clone(),
            move |store| recent_runs(&store, project, seat, before),
        )
        .await
    }
}

fn recent_runs(
    store: &Store,
    project: Option<ProjectId>,
    seat: SeatId,
    before: Option<i64>,
) -> Result<SeatActivityPage, RuntimeError> {
    let seat_project = store.seat_project(seat).map_err(RuntimeError::from_store)?;
    if project.is_some() && seat_project != project {
        return Err(RuntimeError::InvalidChatHistoryQuery(
            "the seat is not in this project".to_owned(),
        ));
    }
    let mut rows = store
        .seat_recent_runs(seat_project, seat, before, PAGE_RUNS + 1)
        .map_err(RuntimeError::from_store)?;
    let next_cursor = (rows.len() > PAGE_RUNS as usize).then(|| {
        rows.truncate(PAGE_RUNS as usize);
        rows.last().map(|row| row.row.to_string())
    });
    let mut runs = Vec::new();
    for row in rows {
        let tools = store
            .run_tool_summary(row.run, FAILED_TOOLS_SHOWN)
            .map_err(RuntimeError::from_store)?;
        runs.push(SeatRun {
            run_id: row.run,
            task_id: row.task,
            state: row.state,
            model: row.model,
            route: row.route_id,
            started_at: row.started_at,
            ended_at: row.ended_at,
            sender: row
                .requester
                .map(|(seat_id, name)| SeatSender { seat_id, name }),
            retry_of: row.retry_of,
            resumed_from: row.resumed_from,
            decision: row.decision,
            tool_calls: tools.calls,
            tool_failures: tools.failures,
            failed_tools: tools
                .failed
                .into_iter()
                .map(|(tool, code)| FailedTool { tool, code })
                .collect(),
        });
    }
    Ok(SeatActivityPage {
        runs,
        next_cursor: next_cursor.flatten(),
    })
}

fn search_page(
    store: &Store,
    project: Option<ProjectId>,
    seat: Option<SeatId>,
    matcher: &Regex,
    cursor: Option<Cursor>,
) -> Result<ChatHistoryPage, RuntimeError> {
    let mut matches = Vec::new();
    // Where the next page starts; `None` once history is exhausted.
    let mut next = cursor;
    'scan: for _ in 0..SCAN_BATCHES {
        let start = next.take();
        let rows = store
            .chat_history_candidates(
                project,
                seat,
                start.as_ref().map(|cursor| &cursor.position),
                u32::from(SCAN_RECORDS) + 1,
            )
            .map_err(RuntimeError::from_store)?;
        next = rows.get(usize::from(SCAN_RECORDS)).map(|row| Cursor {
            position: row.position.clone(),
            skip_blocks: 0,
        });
        for row in rows.iter().take(usize::from(SCAN_RECORDS)) {
            let skip = start
                .as_ref()
                .filter(|cursor| cursor.position == row.position)
                .map_or(0, |cursor| cursor.skip_blocks);
            let blocks = row_text_blocks(store, row)?;
            for (block, (role, text)) in blocks.into_iter().enumerate().skip(skip) {
                let Some(hit) = matcher.find(text) else {
                    continue;
                };
                if matches.len() == PAGE_MATCHES {
                    next = Some(Cursor {
                        position: row.position.clone(),
                        skip_blocks: block,
                    });
                    break 'scan;
                }
                let excerpt = excerpt(text, hit.start());
                matches.push(ChatHistoryMatch {
                    seat_id: row.seat,
                    seat_name: row.seat_name.clone(),
                    project_id: row.project,
                    run_id: row.run,
                    role,
                    created_at: row.position.at.clone(),
                    text: excerpt.to_owned(),
                    text_trimmed: excerpt.len() != text.len(),
                });
            }
        }
        if !matches.is_empty() || next.is_none() {
            break;
        }
    }
    Ok(ChatHistoryPage {
        matches,
        next_cursor: next.map(|cursor| json!(cursor).to_string()),
    })
}

/// The user and assistant text blocks a history row adds, in order. A task input adds only the
/// user messages its transcript does not already hold.
fn row_text_blocks<'row>(
    store: &Store,
    row: &'row ChatHistoryCandidate,
) -> Result<Vec<(Role, &'row str)>, RuntimeError> {
    let messages = match &row.source {
        ChatHistorySource::Transcript(message) => vec![message],
        ChatHistorySource::TaskInput(input) => {
            let mut authored = Vec::new();
            for message in input {
                if message.role() == Role::User
                    && !store
                        .task_transcript_contains(row.run, message.id())
                        .map_err(RuntimeError::from_store)?
                {
                    authored.push(message);
                }
            }
            authored
        }
    };
    Ok(messages
        .into_iter()
        .filter(|message| matches!(message.role(), Role::User | Role::Assistant))
        .flat_map(|message| {
            message
                .content()
                .iter()
                .filter_map(move |block| match block {
                    ContentBlock::Text { text } => Some((message.role(), text.as_str())),
                    _ => None,
                })
        })
        .collect())
}

fn excerpt(text: &str, hit: usize) -> &str {
    if text.chars().nth(EXCERPT_CHARS).is_none() {
        return text;
    }
    let start = text[..hit]
        .char_indices()
        .rev()
        .nth(EXCERPT_CHARS / 2 - 1)
        .map_or(0, |(byte, _)| byte);
    let tail = &text[start..];
    tail.char_indices()
        .nth(EXCERPT_CHARS)
        .map_or(tail, |(end, _)| &tail[..end])
}

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultRequest {
    run_id: RunId,
    sequence: u64,
    #[serde(default)]
    offset: usize,
}

pub(super) async fn read_result(
    runtime: &Runtime,
    caller: &hull_core::RunContext,
    call: &ToolCall,
) -> ToolOutcome {
    let Ok(request) = serde_json::from_value::<ResultRequest>(call.arguments().clone()) else {
        return super::invalid_tool_arguments();
    };
    let owner = caller.owner;
    let project = caller.project();
    let mut secrets = if let Some(project) = project {
        match runtime
            .blocking_call(move || crate::project_secrets::load(project))
            .await
        {
            Ok(secrets) => secrets.into_values().collect::<Vec<_>>(),
            Err(_) => {
                return super::tool_error("search_failed", "Project secrets could not be read.");
            }
        }
    } else {
        Vec::new()
    };
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let result = crate::store_workers::call(
        &runtime.inner.store_workers,
        runtime.inner.store.clone(),
        move |store| {
            let scope = store
                .run_scope(request.run_id)
                .map_err(RuntimeError::from_store)?;
            if !scope.is_some_and(|scope| scope.seat == owner && scope.project == project) {
                return Err(RuntimeError::InvalidChatHistoryQuery(
                    "the run was not found in your conversation".into(),
                ));
            }
            let after = request.sequence.checked_sub(1);
            let records = store
                .run_transcript_after(request.run_id, after, 1)
                .map_err(RuntimeError::from_store)?;
            let Some(record) = records
                .first()
                .filter(|record| record.sequence == request.sequence)
            else {
                return Err(RuntimeError::InvalidChatHistoryQuery(
                    "the message was not found".into(),
                ));
            };
            let results: Vec<_> = record
                .message
                .content()
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result),
                    _ => None,
                })
                .collect();
            if results.is_empty() {
                return Err(RuntimeError::InvalidChatHistoryQuery(
                    "the message has no tool result".into(),
                ));
            }
            let mut value = serde_json::to_value(&results).map_err(|_| {
                RuntimeError::InvalidChatHistoryQuery("the result could not be serialized".into())
            })?;
            redact_result(&mut value, &secrets);
            let text = serde_json::to_string(&value).map_err(|_| {
                RuntimeError::InvalidChatHistoryQuery("the result could not be serialized".into())
            })?;
            let chunk: String = text.chars().skip(request.offset).take(4000).collect();
            let next = request.offset.saturating_add(chunk.chars().count());
            Ok(json!({"text": chunk, "next_offset": (next < text.chars().count()).then_some(next)}))
        },
    )
    .await;
    match result {
        Ok(page) => super::tool_success(page.to_string()),
        Err(error) => super::tool_error("search_failed", error.to_string()),
    }
}

fn redact_result(value: &mut serde_json::Value, secrets: &[String]) {
    let pattern = Regex::new(
        r#"(?i)\b(?:api[_-]?key|(?:access[_-]?|refresh[_-]?)?token|password|passwd|secret|authorization|cookie|credential)["']?\s*[:=]\s*["']?[^,\s}"']+"#,
    );
    fn redact(
        value: &mut serde_json::Value,
        secrets: &[String],
        pattern: &Result<Regex, regex::Error>,
    ) {
        match value {
            serde_json::Value::String(text) => {
                *text = crate::shell::redact_text(text, secrets);
                // Credentials embedded in URL authority are not necessarily named as secrets.
                if text.split_whitespace().any(|part| {
                    part.split_once("://").is_some_and(|(_, rest)| {
                        rest.split('/')
                            .next()
                            .is_some_and(|authority| authority.contains('@'))
                    })
                }) {
                    *text = "[redacted credential URL]".into();
                } else if pattern
                    .as_ref()
                    .map_or(true, |pattern| pattern.is_match(text))
                {
                    *text = "[redacted sensitive result]".into();
                }
            }
            serde_json::Value::Array(items) => items
                .iter_mut()
                .for_each(|item| redact(item, secrets, pattern)),
            serde_json::Value::Object(fields) => fields.iter_mut().for_each(|(key, item)| {
                let sensitive = matches!(
                    key.to_ascii_lowercase().as_str(),
                    "api_key"
                        | "api-key"
                        | "token"
                        | "access_token"
                        | "refresh_token"
                        | "password"
                        | "passwd"
                        | "secret"
                        | "authorization"
                        | "cookie"
                        | "credential"
                );
                if sensitive && item.is_string() {
                    *item = serde_json::Value::String("[redacted sensitive result]".into());
                } else {
                    redact(item, secrets, pattern);
                }
            }),
            _ => {}
        }
    }
    redact(value, secrets, &pattern);
}
