use hull_core::{CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    commands::CommandError,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::sync::Arc;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verifies both literal host sends through one real Runtime and provider."
)]
async fn host_sends_path_like_and_malformed_builtin_text_literally() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("first"),
        text_turn("second"),
    ]));
    let route = RouteId::from("fixture");
    let provider_id = ProviderId::from("fixture");
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "fixture".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::skill(root.path())],
        None,
    )
    .unwrap();
    for text in ["/Users/x/file look", "/compact 'free form"] {
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: runtime.hull_seat_id(),
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: text.into() }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: route.clone(),
                max_output_tokens: None,
            },
        };
        runtime
            .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
    }
    provider.requests(|requests| {
        for (request, expected) in requests
            .iter()
            .zip(["/Users/x/file look", "/compact 'free form"])
        {
            assert!(
                request
                    .messages
                    .iter()
                    .flat_map(Message::content)
                    .any(|block| matches!(block, ContentBlock::Text { text } if text == expected))
            );
        }
        assert_eq!(requests.len(), 2);
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_command_preparation_uses_project_precedence_and_keeps_invocation() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_root = root.path().join("user");
    for directory in [&project_root, &user_root] {
        std::fs::create_dir_all(directory.join(".agents/commands")).unwrap();
    }
    std::fs::write(
        project_root.join(".agents/commands/review.md"),
        "Project review: $1",
    )
    .unwrap();
    std::fs::write(
        user_root.join(".agents/commands/review.md"),
        "User review: $1",
    )
    .unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Project".into(), project_root)
        .await
        .unwrap();
    let registry = runtime
        .command_registry(project, Some(&user_root))
        .await
        .unwrap();
    let expanded = registry
        .expand_message("  /review changes")
        .unwrap()
        .unwrap();
    assert_eq!(expanded.original_message, "  /review changes");
    assert!(
        expanded
            .instruction_layer
            .contains("Project review: changes")
    );
    assert!(!expanded.instruction_layer.contains("User review"));
    assert_eq!(registry.expand_message("ordinary text"), Ok(None));
    assert_eq!(
        registry.expand_message("/Users/x/file"),
        Err(CommandError::NotFound)
    );
    assert_eq!(
        registry.expand_message("/compact 'free form"),
        Err(CommandError::InvalidArguments)
    );
    assert_eq!(
        registry.expand_message("/review 'unclosed"),
        Err(CommandError::InvalidArguments)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
