use super::*;
use hull_runtime::testing::tool_turn;
use std::sync::Mutex;

#[tokio::test]
async fn host_and_project_reject_each_others_task_result_cursors() {
    let root = tempfile::tempdir().unwrap();
    let (target, _worker, lead, lead_task) =
        setup(root.path(), &"worker-result-".repeat(12_000)).await;
    let project_cursor = Arc::new(Mutex::new(None));
    let host_cursor = Arc::new(Mutex::new(None));
    let project_saved = project_cursor.clone();
    let host_saved = host_cursor.clone();
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(move |number, messages| {
        match number {
            0 => tool_turn("project-start", "project.read_work_outcome", serde_json::json!({"task_id": target.task})),
            1 => {
                *project_saved.lock().unwrap() = latest_cursor(messages);
                text_turn("Project cursor saved.")
            }
            2 => tool_turn("host-start", "project.read_work_outcome", serde_json::json!({"project_id": target.project, "task_id": target.task})),
            3 => {
                *host_saved.lock().unwrap() = latest_cursor(messages);
                tool_turn("project-cursor-on-host", "project.read_work_outcome", serde_json::json!({"project_id": target.project, "task_id": target.task, "result_cursor": project_saved.lock().unwrap().clone().unwrap()}))
            }
            4 => text_turn("Project cursor rejected by host."),
            5 => tool_turn("host-cursor-on-project", "project.read_work_outcome", serde_json::json!({"task_id": target.task, "result_cursor": host_saved.lock().unwrap().clone().unwrap()})),
            _ => text_turn("Host cursor rejected by project."),
        }
    }));
    let runtime = runtime(root.path(), target.project, provider.clone()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read result",
    )
    .await;
    send_host(&runtime, RunId::new(), "Read result").await;
    provider.requests(|requests| assert!(requests.last().unwrap().messages.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_cursor" || code == "invalid_tool_arguments")
    ))));
    let second_task = TaskId::new();
    runtime
        .create_task(target.project, second_task, "Read again".into(), lead)
        .await
        .unwrap();
    send(
        &runtime,
        target.project,
        (lead, second_task, RunId::new()),
        "Read result",
    )
    .await;
    provider.requests(|requests| assert!(requests.last().unwrap().messages.iter().flat_map(Message::content).any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_cursor" || code == "invalid_tool_arguments")
    ))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn send_host(runtime: &Runtime, run: RunId, text: &str) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("fixture"),
                    max_output_tokens: None,
                },
                message: Message::from_text(Role::User, text),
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
            .get("attempt")?
            .get("next_cursor")
            .cloned()
    })
}
