use std::sync::Arc;

use hull_core::{ContentBlock, ProjectId, RunId, Scope, SeatModelRoute, TaskId};
use hull_providers::RouteId;
use hull_runtime::{
    Runtime, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};

#[tokio::test]
async fn project_send_message_rejects_self_target_without_saving_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let route_id = RouteId::from("provenance");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "self-message-call",
            "send_message",
            serde_json::json!({"to":"Lead", "text":"SYN-PROV-SELF-MESSAGE-01"}),
        ),
        text_turn("SYN-PROV-SELF-SEND-REJECTED-01"),
    ]));
    let (routes, providers) =
        crate::scripted_registry(route_id.clone(), "provenance", "scripted", provider);
    let runtime = Runtime::open_with_tools(
        root.path(),
        routes,
        providers,
        vec![ToolRegistration::project_send_message(project)],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Provenance fixture".into(), root.path().into())
        .await
        .unwrap();
    let lead = crate::default_lead(&runtime, project).await;
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("provenance").unwrap())
        .await
        .unwrap();

    let caller_run = RunId::new();
    let caller_task = TaskId::new();
    runtime
        .create_task(project, caller_task, "Synthetic user request".into(), lead)
        .await
        .unwrap();
    let mut input = crate::chat_input(lead, caller_run, "SYN-PROV-USER-INPUT-01");
    input.execution.work = Some((Scope::of_project(project), caller_task));
    runtime
        .send_to_seat(input)
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();

    let transcript = runtime
        .transcript_page(Some(project), caller_run, None, 100, 65_536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.content().iter().any(|content| match content {
            ContentBlock::ToolResult(result) => matches!(
                result.outcome(),
                hull_core::ToolOutcome::Error { code, .. } if code == "self_message"
            ),
            _ => false,
        })
    }));
    assert!(transcript.blocks.iter().any(|block| {
        block.message.content().iter().any(|content| {
            matches!(content, ContentBlock::Text { text } if text == "SYN-PROV-SELF-SEND-REJECTED-01")
        })
    }));

    let work = runtime.project_work_page(project, None, 100).await.unwrap();
    assert_eq!(work.total_count, 1);
    assert_eq!(work.items[0].task, caller_task);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
