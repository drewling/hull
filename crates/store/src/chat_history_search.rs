use super::{Message, ProjectId, RunId, SeatId, Store, StoreError, parse_id};
use hull_core::{ContentBlock, Role};
use rusqlite::params;
use serde::Serialize;

const WINDOW_CHARS: usize = 600;

/// One user or assistant text block that contains the searched text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatHistoryMatch {
    pub seat_id: SeatId,
    pub seat_name: String,
    pub project_id: Option<ProjectId>,
    pub run_id: RunId,
    pub role: Role,
    pub created_at: String,
    pub text: String,
    /// True when `text` is a window around the match, not the whole block.
    pub text_trimmed: bool,
}

/// One bounded page of history search results.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatHistorySearchPage {
    pub matches: Vec<ChatHistoryMatch>,
    /// Pass this to the next search to continue with older matches.
    pub next_cursor: Option<i64>,
}

impl Store {
    /// Finds user and assistant text, newest first, in every seat of `project` (every seat
    /// when `None`), including history cleared from context. Tool calls and results are
    /// never returned. Returns at most `limit` matches. `cursor` continues from a previous page
    /// and `next_cursor` is present when older matches remain.
    ///
    /// # Errors
    /// Returns a database or serialization error if persisted rows cannot be read.
    pub fn search_chat_history(
        &self,
        project: Option<ProjectId>,
        seat: Option<SeatId>,
        query: &str,
        cursor: Option<i64>,
        limit: usize,
    ) -> Result<ChatHistorySearchPage, StoreError> {
        let needle = query.to_lowercase();
        // SQL LIKE only folds ASCII case, so a non-ASCII query is filtered in Rust alone.
        let pattern = if needle.is_ascii() {
            let json = serde_json::to_string(&needle)?;
            let escaped = json[1..json.len() - 1]
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{escaped}%")
        } else {
            "%".to_owned()
        };
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT t.id,t.message_json,t.created_at,r.id,s.id,s.name,s.project_id
                   FROM transcripts t JOIN runs r ON r.id=t.run_id JOIN seats s ON s.id=r.seat_id
                  WHERE t.message_json LIKE ?1 ESCAPE '\\'
                    AND (?2 IS NULL OR s.project_id=?2) AND (?3 IS NULL OR s.id=?3)
                    AND (?4 IS NULL OR t.id < ?4)
                  ORDER BY t.id DESC",
            )?;
            let mut rows = statement.query(params![
                pattern,
                project.map(|project| project.to_string()),
                seat.map(|seat| seat.to_string()),
                cursor,
            ])?;
            let mut matches = Vec::new();
            while let Some(row) = rows.next()? {
                let message: Message = serde_json::from_str(&row.get::<_, String>(1)?)?;
                if !matches!(message.role(), Role::User | Role::Assistant) {
                    continue;
                }
                let Some((text, text_trimmed)) =
                    message.content().iter().find_map(|block| match block {
                        ContentBlock::Text { text } => window(text, &needle),
                        _ => None,
                    })
                else {
                    continue;
                };
                if matches.len() == limit {
                    return Ok(ChatHistorySearchPage {
                        next_cursor: matches.last().map(|(_, cursor)| *cursor),
                        matches: matches.into_iter().map(|(entry, _)| entry).collect(),
                    });
                }
                let project_id: Option<String> = row.get(6)?;
                matches.push((
                    ChatHistoryMatch {
                        seat_id: parse_id(&row.get::<_, String>(4)?)?,
                        seat_name: row.get(5)?,
                        project_id: project_id.as_deref().map(parse_id).transpose()?,
                        run_id: parse_id(&row.get::<_, String>(3)?)?,
                        role: message.role(),
                        created_at: row.get(2)?,
                        text,
                        text_trimmed,
                    },
                    row.get(0)?,
                ));
            }
            Ok(ChatHistorySearchPage {
                matches: matches.into_iter().map(|(entry, _)| entry).collect(),
                next_cursor: None,
            })
        })
    }
}

/// The text around the first case-insensitive occurrence of `needle` (already lowercase),
/// whole when short, and whether it was cut.
fn window(text: &str, needle: &str) -> Option<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let needle: Vec<char> = needle.chars().collect();
    let start = (0..=chars.len().checked_sub(needle.len())?).find(|&start| {
        chars[start..start + needle.len()]
            .iter()
            .zip(&needle)
            .all(|(have, want)| have.to_lowercase().eq(want.to_lowercase()))
    })?;
    if chars.len() <= WINDOW_CHARS * 2 {
        return Some((text.to_owned(), false));
    }
    let from = start.saturating_sub(WINDOW_CHARS);
    let to = (start + needle.len() + WINDOW_CHARS).min(chars.len());
    Some((chars[from..to].iter().collect(), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttemptId, RunState};
    use hull_core::{MessageId, ToolCall, ToolCallId, ToolOutcome, ToolResult};
    use tempfile::TempDir;

    #[test]
    fn cleared_history_is_found_without_tool_calls_or_results() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
        let run = RunId::new();
        store
            .begin_run(&crate::NewRun {
                id: run,
                target: hull_core::RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })
            .unwrap();
        let text = |text: &str| ContentBlock::Text {
            text: text.to_owned(),
        };
        let call = ToolCallId::new();
        let messages = [
            (Role::User, vec![text("Where is the Zebra_100% report?")]),
            (
                Role::Assistant,
                vec![
                    text("The zebra_100% report is in Q3."),
                    ContentBlock::ToolCall(
                        ToolCall::new(call, "grep", serde_json::json!({"pattern": "zebra_100%"}))
                            .unwrap(),
                    ),
                ],
            ),
            (
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    call,
                    ToolOutcome::Success {
                        content: vec![text("zebra_100% tool result")],
                    },
                ))],
            ),
        ];
        for (role, content) in messages {
            store
                .append_transcript(
                    run,
                    AttemptId::FIRST,
                    &Message::new(MessageId::new(), role, content),
                )
                .unwrap();
        }
        store
            .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
            .unwrap();
        store
            .clear_transcript_context(None, SeatId::HULL_LEAD)
            .unwrap();

        let found = store
            .search_chat_history(None, None, "ZEBRA_100%", None, 10)
            .unwrap();
        assert_eq!(found.next_cursor, None);
        let texts: Vec<_> = found
            .matches
            .iter()
            .map(|found| found.text.as_str())
            .collect();
        assert_eq!(
            texts,
            [
                "The zebra_100% report is in Q3.",
                "Where is the Zebra_100% report?"
            ]
        );
        assert_eq!(found.matches[0].role, Role::Assistant);
        let first_page = store
            .search_chat_history(None, None, "zebra", None, 1)
            .unwrap();
        let second_page = store
            .search_chat_history(None, None, "zebra", first_page.next_cursor, 1)
            .unwrap();
        assert_eq!(first_page.matches.len(), 1);
        assert!(first_page.next_cursor.is_some());
        assert_eq!(second_page.matches.len(), 1);
        assert_eq!(second_page.next_cursor, None);
    }
}
