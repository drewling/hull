use super::{ContentBlock, Message, MessageId, ProjectId, RunId, SeatId, TaskId, ToolOutcome};
use hull_providers::{ProviderError, ProviderEvent};
use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

#[derive(Clone, Copy)]
pub(super) enum CursorTampering {
    None,
    Scan,
    Text,
}

pub(super) struct TaskResultPageHarness {
    provider: Arc<ScriptedProvider>,
    first_cursor: Arc<Mutex<Option<serde_json::Value>>>,
}

impl TaskResultPageHarness {
    pub(super) fn new(
        task: TaskId,
        other_task: TaskId,
        initial_cursor: Option<serde_json::Value>,
        cursor_tampering: CursorTampering,
        gate: Option<(Arc<Notify>, Arc<Notify>)>,
    ) -> Self {
        let first_cursor = Arc::new(Mutex::new(None));
        let observed_cursor = first_cursor.clone();
        let tampering_sent = AtomicBool::new(false);
        let responder = move |call_number: usize, messages: &[Message]| {
            let response = latest_task_result_response(messages);
            let next_cursor = response
                .as_ref()
                .and_then(|response| response.as_ref())
                .and_then(|response| response.get("next_cursor"))
                .cloned();
            if let Some(cursor) = &next_cursor {
                let mut first = observed_cursor.lock().unwrap();
                if first.is_none() {
                    *first = Some(cursor.clone());
                }
            }
            if call_number == 0 {
                return initial_turn(task, initial_cursor.clone());
            }
            if let Some(cursor) = next_cursor.clone() {
                let tamper = matches!(
                    (cursor_tampering, cursor["phase"].as_str()),
                    (CursorTampering::Scan, Some("scan")) | (CursorTampering::Text, Some("text"))
                );
                if tamper && !tampering_sent.swap(true, Ordering::SeqCst) {
                    return invalid_cursor_turn(task, other_task, &cursor);
                }
            }
            cursor_turn(task, call_number, next_cursor)
        };
        let mut provider = ScriptedProvider::new(Vec::new()).with_responder(responder);
        if let Some((started, release)) = gate {
            provider = provider.with_gate_at_call(1, started, release);
        }
        Self {
            provider: Arc::new(provider),
            first_cursor,
        }
    }

    pub(super) fn provider(&self) -> Arc<ScriptedProvider> {
        self.provider.clone()
    }

    pub(super) fn first_cursor(&self) -> Option<serde_json::Value> {
        self.first_cursor.lock().unwrap().clone()
    }

    pub(super) fn outcomes(&self) -> Vec<ToolOutcome> {
        self.provider.requests(|requests| {
            requests.last().map_or_else(Vec::new, |request| {
                request
                    .messages
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                        _ => None,
                    })
                    .collect()
            })
        })
    }
}

fn initial_turn(
    task: TaskId,
    cursor: Option<serde_json::Value>,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let mut arguments = serde_json::json!({"task_id": task});
    if let Some(cursor) = cursor {
        arguments["cursor"] = cursor;
    }
    tool_turn("page-0", "project.read_task_result", arguments)
}

fn cursor_turn(
    task: TaskId,
    call_number: usize,
    cursor: Option<serde_json::Value>,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    match cursor {
        Some(cursor) => {
            let call_id = format!("page-{call_number}");
            tool_turn(
                &call_id,
                "project.read_task_result",
                serde_json::json!({"task_id": task, "cursor": cursor}),
            )
        }
        None => text_turn("done"),
    }
}

fn latest_task_result_response(messages: &[Message]) -> Option<Option<serde_json::Value>> {
    messages
        .iter()
        .rev()
        .flat_map(|message| message.content().iter().rev())
        .find_map(|block| {
            let ContentBlock::ToolResult(result) = block else {
                return None;
            };
            let response = match result.outcome() {
                ToolOutcome::Success { content } => content.iter().find_map(|block| {
                    let ContentBlock::Text { text } = block else {
                        return None;
                    };
                    serde_json::from_str(text).ok()
                }),
                _ => None,
            };
            Some(response)
        })
}

fn invalid_cursor_turn(
    task: TaskId,
    other_task: TaskId,
    cursor: &serde_json::Value,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    if cursor["phase"] == "scan" {
        return invalid_scan_cursor_turn(task, cursor);
    }
    invalid_text_cursor_turn(task, other_task, cursor)
}

fn invalid_scan_cursor_turn(
    task: TaskId,
    cursor: &serde_json::Value,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    assert!(cursor.get("candidate").is_none());
    assert!(cursor["next_sequence"].as_u64().unwrap() > 1);
    let forged = changed_cursor(cursor, "next_sequence", 1.into());
    assert_eq!(forged["mac"], cursor["mac"]);
    tool_turn(
        "forged-scan",
        "project.read_task_result",
        serde_json::json!({"task_id": task, "cursor": forged}),
    )
}

fn invalid_text_cursor_turn(
    task: TaskId,
    other_task: TaskId,
    cursor: &serde_json::Value,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let length = cursor["serialized_length"].as_i64().unwrap();
    let mutations = [
        ("wrong-task", "task", other_task.to_string().into()),
        (
            "wrong-project",
            "project",
            ProjectId::new().to_string().into(),
        ),
        (
            "wrong-caller",
            "caller_run",
            RunId::new().to_string().into(),
        ),
        (
            "wrong-owner",
            "caller_owner",
            SeatId::new().to_string().into(),
        ),
        (
            "wrong-target",
            "target_run",
            RunId::new().to_string().into(),
        ),
        (
            "wrong-message",
            "message",
            MessageId::new().to_string().into(),
        ),
        ("wrong-length", "serialized_length", (length + 1).into()),
        ("invalid-utf8", "text_offset", 14.into()),
    ];
    let mut calls: Vec<_> = mutations
        .into_iter()
        .map(|(call_id, field, value)| {
            (
                call_id,
                "project.read_task_result",
                serde_json::json!({
                    "task_id": task,
                    "cursor": changed_cursor(cursor, field, value)
                }),
            )
        })
        .collect();
    calls.push((
        "page-1",
        "project.read_task_result",
        serde_json::json!({"task_id": task, "cursor": cursor}),
    ));
    tool_calls_turn(&calls)
}

pub(super) fn changed_cursor(
    cursor: &serde_json::Value,
    field: &str,
    value: serde_json::Value,
) -> serde_json::Value {
    let mut changed = cursor.clone();
    changed[field] = value;
    changed
}
