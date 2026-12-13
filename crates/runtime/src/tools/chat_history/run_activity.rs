//! One run's ordered actions: visible text, tool calls and result metadata, never result bodies.
use crate::{Runtime, RuntimeError};
use hull_core::{ContentBlock, ProjectId, Role, RunId, RunState, SeatId, ToolOutcome};
use hull_store::Store;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const PAGE_MESSAGES: u32 = 20;
const TEXT_CHARS: usize = 1_200;
const VALUE_CHARS: usize = 160;
const MESSAGE_CHARS: usize = 300;

#[derive(Serialize)]
pub struct RunActivityPage {
    pub run_id: RunId,
    pub seat_id: SeatId,
    pub state: RunState,
    pub messages: Vec<Value>,
    pub next_cursor: Option<String>,
}

impl Runtime {
    /// Reads one run's transcript in order, 20 messages a page. The Hull lead may read any run;
    /// a project caller only its own project's runs.
    ///
    /// # Errors
    /// Returns `InvalidChatHistoryQuery` for a bad cursor or a run outside the caller's scope,
    /// and a Store error when saved history cannot be read.
    pub async fn run_activity(
        &self,
        project: Option<ProjectId>,
        run: RunId,
        cursor: Option<String>,
    ) -> Result<RunActivityPage, RuntimeError> {
        let after = cursor
            .as_deref()
            .map(str::parse::<u64>)
            .transpose()
            .map_err(|_| {
                RuntimeError::InvalidChatHistoryQuery("the cursor is not valid".to_owned())
            })?;
        crate::store_workers::call(
            &self.inner.store_workers,
            self.inner.store.clone(),
            move |store| page(&store, project, run, after),
        )
        .await
    }
}

fn page(
    store: &Store,
    project: Option<ProjectId>,
    run: RunId,
    after: Option<u64>,
) -> Result<RunActivityPage, RuntimeError> {
    let scope = store.run_scope(run).map_err(RuntimeError::from_store)?;
    // A missing run and an out-of-scope run look the same.
    let Some(scope) = scope.filter(|scope| project.is_none() || scope.project == project) else {
        return Err(RuntimeError::InvalidChatHistoryQuery(
            "the run was not found in this project".to_owned(),
        ));
    };
    let mut records = store
        .run_transcript_after(run, after, PAGE_MESSAGES + 1)
        .map_err(RuntimeError::from_store)?;
    let more = records.len() > PAGE_MESSAGES as usize;
    records.truncate(PAGE_MESSAGES as usize);
    let next_cursor = more
        .then(|| records.last().map(|record| record.sequence.to_string()))
        .flatten();
    let mut tools = HashMap::new();
    let messages = records
        .iter()
        .filter(|record| {
            matches!(
                record.message.role(),
                Role::User | Role::Assistant | Role::Tool
            )
        })
        .map(|record| {
            let mut message = Map::new();
            message.insert("sequence".into(), json!(record.sequence));
            message.insert("role".into(), json!(record.message.role()));
            let (mut texts, mut calls, mut results) = (Vec::new(), Vec::new(), Vec::new());
            for block in record.message.content() {
                match block {
                    ContentBlock::Text { text } => texts.push(text.as_str()),
                    ContentBlock::ToolCall(call) => {
                        tools.insert(call.id(), call.name().to_owned());
                        calls.push(json!({
                            "call_id": call.id(),
                            "tool": call.name(),
                            "arguments": summarize(call.arguments()),
                        }));
                    }
                    ContentBlock::ToolResult(result) => {
                        let mut entry = outcome(result.outcome());
                        entry["call_id"] = json!(result.call_id());
                        // The call can be on the previous page; call_id still links them.
                        entry["tool"] = json!(tools.get(&result.call_id()));
                        results.push(entry);
                    }
                    ContentBlock::Image { .. } | ContentBlock::File { .. } => {}
                }
            }
            if !texts.is_empty() && record.message.role() != Role::Tool {
                let text = texts.join("\n");
                let (shown, trimmed) = clip(&text, TEXT_CHARS);
                message.insert("text".into(), json!(shown));
                message.insert("text_trimmed".into(), json!(trimmed));
            }
            for (key, items) in [("tool_calls", calls), ("tool_results", results)] {
                if !items.is_empty() {
                    message.insert(key.into(), Value::Array(items));
                }
            }
            Value::Object(message)
        })
        .collect();
    Ok(RunActivityPage {
        run_id: run,
        seat_id: scope.seat,
        state: scope.state,
        messages,
        next_cursor,
    })
}

fn clip(text: &str, limit: usize) -> (&str, bool) {
    text.char_indices()
        .nth(limit)
        .map_or((text, false), |(end, _)| (&text[..end], true))
}

fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "key",
        "authorization",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|marker| name.contains(marker))
}

/// Top-level fields with their types kept (JSON null stays null, `"null"` stays text); long text,
/// nested values and credential-named fields are shortened.
fn summarize(value: &Value) -> Value {
    let Value::Object(fields) = value else {
        return scalar(value);
    };
    Value::Object(
        fields
            .iter()
            .map(|(key, value)| {
                let shown = if sensitive(key) {
                    json!("[redacted]")
                } else {
                    scalar(value)
                };
                (key.clone(), shown)
            })
            .collect(),
    )
}

fn scalar(value: &Value) -> Value {
    match value {
        Value::String(text) => match clip(&redact_url_values(text), VALUE_CHARS) {
            (shown, false) => json!(shown),
            (shown, true) => json!(format!("{shown}... ({} chars)", text.chars().count())),
        },
        Value::Array(items) => json!(format!("[{} items]", items.len())),
        Value::Object(fields) => json!(format!("{{{} fields}}", fields.len())),
        other => other.clone(),
    }
}

/// Keeps a URL useful for identifying a host and path while omitting credentials and opaque parts.
fn redact_url_values(value: &str) -> String {
    let Ok(mut url) = url::Url::parse(value) else {
        return value.to_owned();
    };
    if url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
    {
        return value.to_owned();
    }
    let names: Vec<String> = url
        .query_pairs()
        .map(|(name, _)| name.into_owned())
        .collect();
    if url.set_username("").is_err() || url.set_password(None).is_err() {
        return String::new();
    }
    url.set_fragment(None);
    if names.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut()
            .clear()
            .extend_pairs(names.iter().map(|name| (name, "")));
    }
    url.into()
}

fn outcome(outcome: &ToolOutcome) -> Value {
    match outcome {
        ToolOutcome::Success { content } => {
            let text = content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            // Page and command results are JSON objects: keep their scalar fields (offset, sizes,
            // completeness, exit status) and drop the body.
            let summary = match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(fields)) => Value::Object(
                    fields
                        .iter()
                        .map(|(key, value)| match value {
                            Value::String(body) if body.chars().count() > VALUE_CHARS => {
                                (format!("{key}_chars"), json!(body.chars().count()))
                            }
                            _ if sensitive(key) => (key.clone(), json!("[redacted]")),
                            _ => (key.clone(), scalar(value)),
                        })
                        .collect(),
                ),
                _ => json!({"chars": text.chars().count(), "lines": text.lines().count()}),
            };
            json!({"status": "success", "summary": summary})
        }
        ToolOutcome::Error { code, message } => {
            json!({"status": "error", "code": code, "message": clip(message, MESSAGE_CHARS).0})
        }
        ToolOutcome::Denied { reason } => {
            json!({"status": "denied", "message": clip(reason, MESSAGE_CHARS).0})
        }
        ToolOutcome::Cancelled => json!({"status": "cancelled"}),
    }
}
