use std::sync::Arc;

use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatModelRoute,
    SeatModelTarget, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the full Runtime self-message rejection from user input through persisted-work assertion."
)]
async fn project_send_message_rejects_self_target_without_saving_work() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let route_id = RouteId::from("provenance");
    let provider_id = ProviderId::from("provenance");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "self-message-call",
            "send_message",
            serde_json::json!({"to":"Lead", "text":"SYN-PROV-SELF-MESSAGE-01"}),
        ),
        text_turn("SYN-PROV-SELF-SEND-REJECTED-01"),
    ]));
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "provenance".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_send_message(project)],
        None,
    )
    .unwrap();
    runtime
        .create_project(project, "Provenance fixture".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    let selection = runtime.seat_model_selection(project, lead).await.unwrap();
    runtime
        .request_seat_model_change(
            project,
            lead,
            selection.selection.revision,
            SeatModelTarget::Explicit(SeatModelRoute::new("provenance").unwrap()),
        )
        .await
        .unwrap();

    let caller_run = RunId::new();
    let caller_message = MessageId::new();
    let caller_task = TaskId::new();
    runtime
        .create_task(project, caller_task, "Synthetic user request".into(), lead)
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: lead,
                message: Message::new(
                    caller_message,
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "SYN-PROV-USER-INPUT-01".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: caller_run,
                    work: Some((Scope::of_project(project), caller_task)),
                    route: route_id,
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();

    let transcript = runtime
        .transcript_content_page(Some(project), caller_run, None, 100, 65_536)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.id() == caller_message
            && block.message.role() == Role::User
            && block.message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text } if text == "SYN-PROV-USER-INPUT-01")
            })
    }));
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
