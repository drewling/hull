use super::{ContentBlock, Message, MessageId, ProjectId, RunId, SeatId, TaskId, ToolOutcome};
use futures_util::stream;
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderRequest, ProviderStream,
};
use hull_runtime::testing::{text_turn, tool_calls_turn, tool_turn};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
pub(super) enum CursorTampering {
    None,
    Scan,
    Text,
}

pub(super) struct TaskResultPageProvider {
    task: TaskId,
    other_task: TaskId,
    initial_cursor: Option<serde_json::Value>,
    cursor_tampering: CursorTampering,
    tampering_sent: AtomicBool,
    gate: Option<(Arc<Notify>, Arc<Notify>)>,
    calls: AtomicUsize,
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
    first_cursor: Arc<Mutex<Option<serde_json::Value>>>,
}

impl TaskResultPageProvider {
    pub(super) fn new(
        task: TaskId,
        other_task: TaskId,
        initial_cursor: Option<serde_json::Value>,
        cursor_tampering: CursorTampering,
        gate: Option<(Arc<Notify>, Arc<Notify>)>,
    ) -> Self {
        Self {
            task,
            other_task,
            initial_cursor,
            cursor_tampering,
            tampering_sent: AtomicBool::new(false),
            gate,
            calls: AtomicUsize::new(0),
            requests: Arc::new(Mutex::new(Vec::new())),
            first_cursor: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn first_cursor(&self) -> Option<serde_json::Value> {
        self.first_cursor.lock().unwrap().clone()
    }

    pub(super) fn outcomes(&self) -> Vec<ToolOutcome> {
        let messages = self
            .requests
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default();
        messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
            .collect()
    }
}

impl TaskResultPageProvider {
    async fn response_turn(
        &self,
        call_number: usize,
        messages: Vec<Message>,
    ) -> Vec<Result<ProviderEvent, ProviderError>> {
        self.requests.lock().unwrap().push(messages.clone());
        let response = latest_task_result_response(&messages);
        let next_cursor = response
            .as_ref()
            .and_then(|response| response.as_ref())
            .and_then(|response| response.get("next_cursor"))
            .cloned();
        if let Some(cursor) = &next_cursor {
            let mut first = self.first_cursor.lock().unwrap();
            if first.is_none() {
                *first = Some(cursor.clone());
            }
        }
        if call_number == 0 {
            return initial_turn(self.task, self.initial_cursor.clone());
        }
        if call_number == 1 {
            if let Some((started, release)) = &self.gate {
                started.notify_one();
                release.notified().await;
            }
        }
        if let Some(cursor) = next_cursor.clone() {
            let tamper = matches!(
                (self.cursor_tampering, cursor["phase"].as_str()),
                (CursorTampering::Scan, Some("scan")) | (CursorTampering::Text, Some("text"))
            );
            if tamper && !self.tampering_sent.swap(true, Ordering::SeqCst) {
                return invalid_cursor_turn(self.task, self.other_task, cursor);
            }
        }
        cursor_turn(self.task, call_number, next_cursor)
    }
}

impl Provider for TaskResultPageProvider {
    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        let messages = request.messages().to_vec();
        Box::pin(async move {
            let turn = self.response_turn(call_number, messages).await;
            Ok(Box::pin(stream::iter(turn)) as ProviderStream)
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
    cursor: serde_json::Value,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    if cursor["phase"] == "scan" {
        assert!(cursor["candidate"].is_null());
        assert!(cursor["next_sequence"].as_u64().unwrap() > 1);
        let forged = changed_cursor(&cursor, "next_sequence", 1.into());
        assert_eq!(forged["mac"], cursor["mac"]);
        return tool_turn(
            "forged-scan",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": forged}),
        );
    }
    let wrong_task = changed_cursor(&cursor, "task", other_task.to_string().into());
    let wrong_project = changed_cursor(&cursor, "project", ProjectId::new().to_string().into());
    let wrong_caller = changed_cursor(&cursor, "caller_run", RunId::new().to_string().into());
    let wrong_owner = changed_cursor(&cursor, "caller_owner", SeatId::new().to_string().into());
    let wrong_target = changed_cursor(&cursor, "target_run", RunId::new().to_string().into());
    let wrong_message = changed_cursor(&cursor, "message", MessageId::new().to_string().into());
    let row_id = cursor["row_id"].as_i64().unwrap();
    let wrong_row = changed_cursor(&cursor, "row_id", (row_id + 1).into());
    let invalid_utf8 = changed_cursor(&cursor, "text_offset", 14.into());
    tool_calls_turn(&[
        (
            "wrong-task",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_task}),
        ),
        (
            "wrong-project",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_project}),
        ),
        (
            "wrong-caller",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_caller}),
        ),
        (
            "wrong-owner",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_owner}),
        ),
        (
            "wrong-target",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_target}),
        ),
        (
            "wrong-message",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_message}),
        ),
        (
            "wrong-row",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": wrong_row}),
        ),
        (
            "invalid-utf8",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": invalid_utf8}),
        ),
        (
            "page-1",
            "project.read_task_result",
            serde_json::json!({"task_id": task, "cursor": cursor}),
        ),
    ])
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
