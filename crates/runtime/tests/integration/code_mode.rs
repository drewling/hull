use std::sync::Arc;

use hull_core::{ContentBlock, Message, MessageId, Role, RunId, ToolOutcome};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn code_mode_dispatches_available_tools_and_rejects_terminal_calls() {
    let scratch = tempfile::tempdir().unwrap();
    let route = RouteId::from("code-mode-test");
    let provider_id = ProviderId::from("code-mode-provider");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "code",
            "code_mode",
            serde_json::json!({"code": "text(await tools['list_projects']({})); text(await tools['project.ask_user']({})); text(await tools['project.complete_work']({})); text(await tools['answer_decision']({}));"}),
        ),
        text_turn("Done"),
        tool_turn(
            "code-fails",
            "code_mode",
            serde_json::json!({
                "code":"await tools['list_projects']({}); throw new Error('script failed');"
            }),
        ),
        text_turn("Done"),
    ]));
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![],
        None,
    )
    .unwrap();
    for _ in 0..2 {
        runtime
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat: runtime.hull_seat_id(),
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "List projects".into(),
                        }],
                    ),
                    execution: SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route: route.clone(),
                        max_output_tokens: None,
                    },
                },
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
    }
    provider.requests(|requests| {
        assert!(
            requests[0]
                .tools
                .iter()
                .any(|tool| tool.name == "code_mode")
        );
        let text = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .find_map(|block| {
                if let ContentBlock::ToolResult(result) = block
                    && let ToolOutcome::Success { content } = result.outcome()
                    && let Some(ContentBlock::Text { text }) = content.first()
                {
                    Some(text)
                } else {
                    None
                }
            })
            .expect("code mode result");
        assert!(text.contains("\"status\":\"success\""), "{text}");
        assert_eq!(text.matches("tool_unavailable").count(), 3, "{text}");
        assert!(requests[3].messages.iter().flat_map(Message::content).any(|block| matches!(block,
            ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, message } if code == "code_mode_failed" && message.contains("script failed") && message.contains("list_projects: success"))
        )));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
