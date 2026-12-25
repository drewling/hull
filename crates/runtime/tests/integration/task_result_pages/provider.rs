use super::{ContentBlock, Message, TaskId, ToolOutcome};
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
                .and_then(|response| response.get("attempt"))
                .and_then(|attempt| attempt.get("next_cursor"))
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
            if let Some(cursor) = next_cursor.as_ref().and_then(serde_json::Value::as_str)
                && matches!(cursor_tampering, CursorTampering::Text)
                && !tampering_sent.swap(true, Ordering::SeqCst)
            {
                return invalid_cursor_turn(task, other_task, cursor);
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
        arguments["result_cursor"] = cursor;
    }
    tool_turn("page-0", "project.read_work_outcome", arguments)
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
                "project.read_work_outcome",
                serde_json::json!({"task_id": task, "result_cursor": cursor}),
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
    cursor: &str,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let (offset, mac) = cursor.split_once('.').unwrap();
    let flipped_mac = format!(
        "{}{}",
        &mac[..mac.len() - 1],
        if mac.ends_with('A') { 'B' } else { 'A' }
    );
    let attempts = [
        ("wrong-task", other_task, cursor.to_owned()),
        (
            "wrong-offset",
            task,
            format!("{}.{mac}", offset.parse::<u64>().unwrap() + 1),
        ),
        ("wrong-mac", task, format!("{offset}.{flipped_mac}")),
        ("malformed", task, "not-a-token".to_owned()),
    ];
    let mut calls: Vec<_> = attempts
        .into_iter()
        .map(|(call_id, task, cursor)| {
            (
                call_id,
                "project.read_work_outcome",
                serde_json::json!({"task_id": task, "result_cursor": cursor}),
            )
        })
        .collect();
    calls.push((
        "page-1",
        "project.read_work_outcome",
        serde_json::json!({"task_id": task, "result_cursor": cursor}),
    ));
    tool_calls_turn(&calls)
}
