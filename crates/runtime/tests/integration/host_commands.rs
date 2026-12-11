use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::sync::Arc;

async fn setup(root: &std::path::Path) -> (Runtime, Arc<ScriptedProvider>) {
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let route = Route::new(
        RouteId::from("route"),
        ProviderId::from("provider"),
        "https://example.invalid",
        "model",
        None,
    );
    let runtime = Runtime::open_with_tools(
        root,
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("provider"),
            name: "provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::skill(root)],
        None,
    )
    .await
    .unwrap();
    (runtime, provider)
}

fn input(runtime: &Runtime, text: &str, run: RunId) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        seat: runtime.hull_seat_id(),
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: text.into() }],
        ),
        execution: SeatMessageExecution {
            run,
            work: None,
            route: RouteId::from("route"),
            max_output_tokens: None,
        },
    }
}

#[tokio::test]
async fn rejected_host_dispatch_clears_its_attempted_activity() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "missing",
            "project.list_active_work",
            serde_json::json!({"project_id":ProjectId::new()}),
        ),
        text_turn("Done"),
    ]));
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![Route::new(
            RouteId::from("route"),
            ProviderId::from("provider"),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("provider"),
            name: "provider".into(),
            adapter: provider,
        }],
    )
    .await
    .unwrap();
    let run = RunId::new();
    let activity = runtime.prepare_tool_activity(run).unwrap();
    runtime
        .send_to_seat_with_cancellation(
            input(&runtime, "Check work", run),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let page = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(page.blocks.iter().flat_map(|block| block.message.content()).any(|block|
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { .. }))));
    let snapshot = activity.snapshot();
    // Begin, end and terminal transitions occurred despite the backend rejection.
    assert_eq!(snapshot.sequence, 3);
    assert_eq!(snapshot.phase, hull_runtime::ToolActivityPhase::Finished);
    assert_eq!(snapshot.description, None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
#[tokio::test]
async fn host_model_can_load_user_skill_without_project_authority() {
    let root = tempfile::tempdir().unwrap();
    let skill = root.path().join(".agents/skills/review/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: review\ndescription: Review work\n---\nUser instructions\n",
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("call", "skill", serde_json::json!({"name":"review"})),
        tool_turn(
            "invalid",
            "skill",
            serde_json::json!({"name":"review","extra":true}),
        ),
        text_turn("done"),
    ]));
    let route = Route::new(
        RouteId::from("route"),
        ProviderId::from("provider"),
        "https://example.invalid",
        "model",
        None,
    );
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("provider"),
            name: "provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::skill(root.path())],
        None,
    )
    .await
    .unwrap();
    let run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            input(&runtime, "Use the review skill", run),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    provider.requests(|requests| {
        let names: Vec<_> = requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        assert!(names.contains(&"skill"));
        assert!(names.contains(&"project.ask_user"));
    });
    let transcript = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    let result = transcript
        .blocks
        .iter()
        .flat_map(|block| block.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .unwrap();
    let ToolOutcome::Success { content } = result else {
        panic!("host skill should load")
    };
    let skill = skill.canonicalize().unwrap();
    assert!(content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("User instructions") && text.contains(skill.to_str().unwrap()))));
    assert!(transcript.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_tool_arguments"))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
#[tokio::test]
async fn project_skill_overrides_host_skill_without_duplicate_tool_schemas() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_skill = root.path().join(".agents/skills/review/SKILL.md");
    let project_skill = project_root.join(".agents/skills/review/SKILL.md");
    for (path, body) in [
        (&user_skill, "User instructions"),
        (&project_skill, "Project instructions"),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            format!("---\nname: review\ndescription: Review work\n---\n{body}\n"),
        )
        .unwrap();
    }
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("call", "skill", serde_json::json!({"name":"review"})),
        tool_turn("invalid", "skill", serde_json::json!({"name":"../outside"})),
        text_turn("done"),
    ]));
    let route = Route::new(
        RouteId::from("route"),
        ProviderId::from("provider"),
        "https://example.invalid",
        "model",
        None,
    );
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("provider"),
            name: "provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::skill(root.path())],
        None,
    )
    .await
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(project, "Project".into(), project_root)
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    let run = RunId::new();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("route"),
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Review".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        assert_eq!(
            requests[0]
                .tools
                .iter()
                .filter(|tool| tool.name == "skill")
                .count(),
            1
        );
        assert!(requests[0].messages.iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("hull-team") && text.contains("hull-work") && text.contains("hull-questions"))
        }));
    });
    let transcript = runtime
        .transcript_page(Some(project), run, None, 100, 65536)
        .await
        .unwrap();
    let result = transcript
        .blocks
        .iter()
        .flat_map(|block| block.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .unwrap();
    let ToolOutcome::Success { content } = result else {
        panic!("skill should succeed")
    };
    assert!(content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("Project instructions") && !text.contains("User instructions"))));
    assert!(transcript.blocks.iter().flat_map(|block| block.message.content()).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "skill_unavailable"))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn missing_home_discovery_does_not_invent_a_user_skill_root() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, provider) = setup(root.path()).await;
    let registry = runtime.host_command_registry(None).await.unwrap();
    assert!(registry.entries().iter().any(|entry| entry.name == "help"));
    assert!(registry.entries().iter().all(|entry| {
        entry.scope.is_none()
            && entry
                .source
                .as_ref()
                .is_none_or(|source| source.to_string_lossy().starts_with("hull:skill/"))
    }));
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_command_file_reference_is_rejected_without_project_and_does_not_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("review.md"), "Review @notes.txt").unwrap();
    let (runtime, provider) = setup(root.path()).await;
    assert!(
        runtime
            .send_to_seat_with_cancellation(
                input(&runtime, "/review", RunId::new()),
                tokio_util::sync::CancellationToken::new()
            )
            .await
            .is_err()
    );
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
