use crate::{Runtime, RuntimeError};
use hull_core::{ContentBlock, ProjectId, Role, RunId, SeatId, ToolCall, ToolOutcome};
use hull_store::{ChatHistoryPosition, ChatHistorySource, Store};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::json;

const PAGE_MATCHES: usize = 50;
const SCAN_RECORDS: u16 = 64;
const EXCERPT_CHARS: usize = 1_200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    seat_id: Option<SeatId>,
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
    match runtime
        .search_chat_history(project, request.seat_id, request.query, request.cursor)
        .await
    {
        Ok(page) => super::tool_success(json!(page).to_string()),
        Err(error @ RuntimeError::InvalidChatHistoryQuery(_)) => {
            super::tool_error("invalid_tool_arguments", error.to_string())
        }
        Err(error) => super::tool_error(
            "search_failed",
            format!("Chat history could not be read: {error}"),
        ),
    }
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

fn search_page(
    store: &Store,
    project: Option<ProjectId>,
    seat: Option<SeatId>,
    matcher: &Regex,
    cursor: Option<Cursor>,
) -> Result<ChatHistoryPage, RuntimeError> {
    let rows = store
        .chat_history_candidates(
            project,
            seat,
            cursor.as_ref().map(|c| &c.position),
            u32::from(SCAN_RECORDS) + 1,
        )
        .map_err(RuntimeError::from_store)?;
    let mut matches = Vec::new();
    let mut next = None;
    'rows: for (index, row) in rows.into_iter().enumerate() {
        if index == usize::from(SCAN_RECORDS) {
            next = Some(Cursor {
                position: row.position,
                skip_blocks: 0,
            });
            break;
        }
        let skip = cursor
            .as_ref()
            .filter(|c| c.position == row.position)
            .map_or(0, |c| c.skip_blocks);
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
            .filter(|m| matches!(m.role(), Role::User | Role::Assistant))
            .flat_map(|m| {
                m.content().iter().filter_map(move |b| match b {
                    ContentBlock::Text { text } => Some((m.role(), text)),
                    _ => None,
                })
            });
        for (block, (role, text)) in blocks.enumerate().skip(skip) {
            let Some(hit) = matcher.find(text) else {
                continue;
            };
            if matches.len() == PAGE_MATCHES {
                next = Some(Cursor {
                    position: row.position,
                    skip_blocks: block,
                });
                break 'rows;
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
    let next = next.map(|cursor| json!(cursor).to_string());
    Ok(ChatHistoryPage {
        matches,
        next_cursor: next,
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
