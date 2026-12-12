use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    commands::CommandError,
    testing::{ScriptedProvider, text_turn},
};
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
    let runtime = Runtime::open_with_tools(
        root.path(),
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
    .await
    .unwrap();
    for text in ["/Users/x/file look", "/compact 'free form"] {
        let input = DeliverSeatMessageInput {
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
    let runtime = Runtime::open_local(root.path()).await.unwrap();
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
        Err(CommandError::BuiltIn)
    );
    assert_eq!(
        registry.expand_message("/review 'unclosed"),
        Err(CommandError::InvalidArguments)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn attachment(runtime: &Runtime) -> ContentBlock {
    ContentBlock::File {
        artifact: runtime
            .write_file_attachment(b"shot".to_vec())
            .await
            .unwrap(),
        name: "shot.txt".into(),
    }
}

async fn hull_chat(
    root: &std::path::Path,
    turns: usize,
) -> (Runtime, Arc<ScriptedProvider>, RouteId) {
    let provider = Arc::new(ScriptedProvider::new(
        (0..turns).map(|_| text_turn("ok")).collect(),
    ));
    let route = RouteId::from("fixture");
    let provider_id = ProviderId::from("fixture");
    let runtime = Runtime::open_with_tools(
        root,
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
        vec![ToolRegistration::skill(root)],
        None,
    )
    .await
    .unwrap();
    (runtime, provider, route)
}

async fn send_blocks(
    runtime: &Runtime,
    route: &RouteId,
    blocks: Vec<ContentBlock>,
) -> Result<(), hull_runtime::RuntimeError> {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(MessageId::new(), Role::User, blocks),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await?
        .wait_for_completion()
        .await
        .map(|_| ())
}

#[tokio::test]
async fn hull_chat_command_and_skill_keep_their_meaning_with_attachments() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".agents/commands")).unwrap();
    std::fs::write(root.path().join(".agents/commands/review.md"), "Review: $1").unwrap();
    std::fs::create_dir_all(root.path().join(".agents/skills/deploy")).unwrap();
    std::fs::write(
        root.path().join(".agents/skills/deploy/SKILL.md"),
        "---\nname: deploy\ndescription: Ship it.\n---\nDEPLOY-STEPS",
    )
    .unwrap();
    let (runtime, provider, route) = hull_chat(root.path(), 2).await;

    send_blocks(
        &runtime,
        &route,
        vec![
            ContentBlock::Text {
                text: "/review now".into(),
            },
            attachment(&runtime).await,
        ],
    )
    .await
    .unwrap();
    send_blocks(
        &runtime,
        &route,
        vec![
            ContentBlock::Text {
                text: "/deploy".into(),
            },
            attachment(&runtime).await,
        ],
    )
    .await
    .unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let command = requests[0]
            .messages
            .iter()
            .find(|message| message.content().iter().any(|block| matches!(block, ContentBlock::File { .. })))
            .unwrap();
        assert!(matches!(&command.content()[0], ContentBlock::Text { text } if text.contains("Review: now")));
        assert!(matches!(&command.content()[1], ContentBlock::Text { text } if text == "/review now"));
        assert!(matches!(&command.content()[2], ContentBlock::File { name, .. } if name == "shot.txt"));
        let loaded_skill = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::ToolResult(result) if format!("{result:?}").contains("DEPLOY-STEPS")));
        assert!(loaded_skill, "the named skill loads even with a file attached");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn hull_chat_reports_a_built_in_command_with_attachments_before_sending() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, provider, route) = hull_chat(root.path(), 0).await;

    let error = send_blocks(
        &runtime,
        &route,
        vec![
            ContentBlock::Text {
                text: "/compact".into(),
            },
            attachment(&runtime).await,
        ],
    )
    .await
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("cannot be sent with attachments"),
        "{error}"
    );
    provider.requests(|requests| assert!(requests.is_empty()));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
