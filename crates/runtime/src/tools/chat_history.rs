use crate::{Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ProjectId, Role, RunId, RunState, SeatId, TaskId, ToolCall, ToolOutcome,
};
use hull_store::{ChatHistoryPosition, ChatHistorySource, Store};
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
                "description": "Search past user and assistant chat text, including history cleared from context. Tool calls and tool results are excluded. A project run searches that project's seats; the Hull lead searches all seats. Case-insensitive plain-text match, newest first, at most 50 matches per page. Each call searches up to 512 history records to find matches. Pass next_cursor as cursor to continue when present. Long text is trimmed around the match. Pass seat_id without query for that seat's 20 most recent runs instead: each with its task, run, model, who asked, how its tool calls ended, and retry_of after a failure or interruption, or resumed_from and decision for an Inbox continuation. Pass run_id alone (from those listings) to read that run in order, 20 messages per page: visible text, each tool call's name and argument summary (typed values kept, long text trimmed, credential-named fields redacted) and each result's status, error and scalar fields such as offset, size, truncation or exit code. Result bodies are not returned. Pass next_cursor as cursor until it is null; the run must belong to the caller's scope.",
            "properties": {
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
    let mut next = cursor;
    for _ in 0..SCAN_BATCHES {
        let rows = store
            .chat_history_candidates(
                project,
                seat,
                next.as_ref().map(|cursor| &cursor.position),
                u32::from(SCAN_RECORDS) + 1,
            )
            .map_err(RuntimeError::from_store)?;
        let mut after_batch = None;
        for (index, row) in rows.into_iter().enumerate() {
            if index == usize::from(SCAN_RECORDS) {
                after_batch = Some(Cursor {
                    position: row.position,
                    skip_blocks: 0,
                });
                break;
            }
            let skip = next
                .as_ref()
                .filter(|cursor| cursor.position == row.position)
                .map_or(0, |cursor| cursor.skip_blocks);
            let messages = match row.source {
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
            let blocks = messages
                .iter()
                .filter(|message| matches!(message.role(), Role::User | Role::Assistant))
                .flat_map(|message| {
                    message
                        .content()
                        .iter()
                        .filter_map(move |block| match block {
                            ContentBlock::Text { text } => Some((message.role(), text)),
                            _ => None,
                        })
                });
            for (block, (role, text)) in blocks.enumerate().skip(skip) {
                let Some(hit) = matcher.find(text) else {
                    continue;
                };
                if matches.len() == PAGE_MATCHES {
                    return Ok(ChatHistoryPage {
                        matches,
                        next_cursor: Some(
                            json!(Cursor {
                                position: row.position,
                                skip_blocks: block,
                            })
                            .to_string(),
                        ),
                    });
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
        let Some(after_batch) = after_batch else {
            return Ok(ChatHistoryPage {
                matches,
                next_cursor: None,
            });
        };
        if !matches.is_empty() {
            return Ok(ChatHistoryPage {
                matches,
                next_cursor: Some(json!(after_batch).to_string()),
            });
        }
        next = Some(after_batch);
    }
    Ok(ChatHistoryPage {
        matches,
        next_cursor: next.map(|cursor| json!(cursor).to_string()),
    })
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
