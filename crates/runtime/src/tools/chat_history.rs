use crate::{Runtime, RuntimeError};
use hull_core::{ContentBlock, ProjectId, Role, SeatId, ToolCall, ToolOutcome};
use hull_store::{ChatHistoryPosition, ChatHistorySource, Store};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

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
    if request.query.is_empty() {
        return super::invalid_tool_arguments();
    }
    let Ok(cursor) = request
        .cursor
        .as_deref()
        .map(serde_json::from_str::<Cursor>)
        .transpose()
    else {
        return super::invalid_tool_arguments();
    };
    let matcher = match RegexBuilder::new(&regex::escape(&request.query))
        .case_insensitive(true)
        .build()
    {
        Ok(matcher) => matcher,
        Err(_) => {
            return super::tool_error(
                "invalid_tool_arguments",
                "Search text exceeds the matcher's size limit.",
            );
        }
    };
    let root = runtime.inner.artifact_root.clone();
    match crate::store_workers::call(
        &runtime.inner.store_workers,
        runtime.inner.store.clone(),
        move |store| search_page(&store, &root, project, request.seat_id, &matcher, cursor),
    )
    .await
    {
        Ok(page) => super::tool_success(page.to_string()),
        Err(error) => super::tool_error(
            "search_failed",
            format!("Chat history could not be read: {error}"),
        ),
    }
}

fn search_page(
    store: &Store,
    root: &Path,
    project: Option<ProjectId>,
    seat: Option<SeatId>,
    matcher: &Regex,
    cursor: Option<Cursor>,
) -> Result<Value, RuntimeError> {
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
            ChatHistorySource::TaskInput { project, artifact } => {
                let input = crate::workflows::read_work_execution_input(root, project, &artifact)?;
                let mut authored = Vec::new();
                for message in input.messages {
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
            matches.push(json!({
                "seat_id": row.seat, "seat_name": row.seat_name, "project_id": row.project,
                "run_id": row.run, "role": role, "created_at": row.position.at,
                "text": excerpt, "text_trimmed": excerpt.len() != text.len(),
            }));
        }
    }
    let next = next.map(|cursor| json!(cursor).to_string());
    Ok(json!({"matches": matches, "next_cursor": next, "truncated": next.is_some()}))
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
