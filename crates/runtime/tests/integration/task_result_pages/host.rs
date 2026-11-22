use super::*;
use hull_runtime::testing::tool_turn;
use std::sync::Mutex;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the complete bounded multi-page Hull result retrieval path."
)]
async fn host_result_pages_continue_with_attempt_bound_cursors() {
    let root = tempfile::tempdir().unwrap();
    let result = "worker-result-".repeat(12_000);
    let (target, _worker, _lead, _other_task) = setup(root.path(), &result).await;
    let first_cursor = Arc::new(Mutex::new(None));
    let observed_cursor = Arc::clone(&first_cursor);
    let project = target.project;
    let task = target.task;
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call_number, messages| {
            if call_number == 0 {
                return tool_turn(
                    "host-result-0",
                    "project.read_task_result",
                    serde_json::json!({"project_id": project, "task_id": task}),
                );
            }
            let cursor = latest_cursor(messages);
            if let Some(cursor) = cursor {
                let mut first = observed_cursor.lock().unwrap();
                if first.is_none() {
                    *first = Some(cursor.clone());
                }
                tool_turn(
                    &format!("host-result-{call_number}"),
                    "project.read_task_result",
                    serde_json::json!({
                        "project_id": project,
                        "task_id": task,
                        "cursor": cursor
                    }),
                )
            } else {
                text_turn("Finished reading the worker result.")
            }
        },
    ));
    let runtime = runtime(root.path(), target.project, provider.clone());
    runtime.pin_project_roots().await.unwrap();
    send_host(&runtime, RunId::new(), "Read the worker result").await;

    let cursor = first_cursor.lock().unwrap().clone().unwrap();
    assert_eq!(cursor["version"], 4);
    assert!(
        cursor["caller_attempt"]
            .as_u64()
            .is_some_and(|attempt| attempt > 0)
    );
    let outcomes = provider.requests(|requests| {
        requests.last().map_or_else(Vec::new, |request| {
            request
                .messages
                .iter()
                .flat_map(Message::content)
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    });
    let mut pages = Vec::new();
    for outcome in &outcomes {
        let ToolOutcome::Success { content } = outcome else {
            continue;
        };
        let [ContentBlock::Text { text }] = content.as_slice() else {
            panic!("expected a task-result JSON page");
        };
        let page: serde_json::Value = serde_json::from_str(text).unwrap();
        if let Some(result) = page["result"].as_str() {
            pages.push(result.to_owned());
        }
    }
    assert!(pages.len() > 1, "page outcomes: {outcomes:?}");
    assert_eq!(pages.concat(), result);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_result_rejects_a_cursor_from_another_attempt() {
    let root = tempfile::tempdir().unwrap();
    let result = "worker-result-".repeat(12_000);
    let (target, _worker, _lead, _other_task) = setup(root.path(), &result).await;
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call_number, messages| match call_number {
            0 => tool_turn(
                "host-result-start",
                "project.read_task_result",
                serde_json::json!({"project_id": target.project, "task_id": target.task}),
            ),
            1 => {
                let mut cursor = latest_cursor(messages).expect("first page cursor");
                let attempt = cursor["caller_attempt"]
                    .as_u64()
                    .expect("attempt-bound cursor");
                cursor["caller_attempt"] = serde_json::json!(attempt + 1);
                tool_turn(
                    "host-result-forged-cursor",
                    "project.read_task_result",
                    serde_json::json!({
                        "project_id": target.project,
                        "task_id": target.task,
                        "cursor": cursor
                    }),
                )
            }
            _ => text_turn("The stale cursor was rejected."),
        },
    ));
    let runtime = runtime(root.path(), target.project, provider.clone());
    runtime.pin_project_roots().await.unwrap();
    send_host(&runtime, RunId::new(), "Read the worker result").await;

    provider.requests(|requests| {
        let outcomes = requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            });
        assert!(outcomes.into_iter().any(|outcome| matches!(
            outcome,
            ToolOutcome::Error { code, .. } if code == "invalid_cursor"
        )));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn send_host(runtime: &Runtime, run: RunId, text: &str) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("fixture"),
                    max_output_tokens: None,
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

fn latest_cursor(messages: &[Message]) -> Option<serde_json::Value> {
    let result = messages
        .iter()
        .rev()
        .flat_map(|message| message.content().iter().rev())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result),
            _ => None,
        })?;
    let ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    content.iter().find_map(|block| {
        let ContentBlock::Text { text } = block else {
            return None;
        };
        serde_json::from_str::<serde_json::Value>(text)
            .ok()?
            .get("next_cursor")
            .cloned()
    })
}
