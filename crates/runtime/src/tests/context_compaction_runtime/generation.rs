use super::*;

#[tokio::test]
async fn public_generation_compacts_prompt_without_rewriting_durable_transcript() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        None,
        None,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            project,
            "automatic-compaction-history".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "compaction-worker".into(), "worker".into())
        .await
        .unwrap();
    let source_message = Message::from_text(Role::User, "inspect the large output and finish");
    let source_input = vec![source_message.clone()];
    runtime
        .create_task_with_input(
            project,
            task,
            "inspect the large output and finish".into(),
            seat,
            source_input,
        )
        .await
        .unwrap();
    let source_id = source_message.id();
    let run = RunId::new();
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(1024),
            },
            vec![source_message],
            None,
        )
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3, "proposal, summary, retry");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert_public_compaction_requests(&observed_requests, source_id);

    let durable_history = runtime.load_transcript_history(run).await.unwrap();
    assert_large_tool_result_is_preserved(&durable_history);
    assert!(
        durable_history.iter().any(|message| {
            message.role() == Role::Assistant
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text == "compacted answer")
                })
        }),
        "generation must resume and save an assistant answer after the summary"
    );

    assert!(
        !durable_history
            .iter()
            .filter(|message| message.covered_up_to().is_none())
            .flat_map(Message::content)
            .any(|block| {
                matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
            }),
        "the prompt summary is not rewritten into the durable transcript"
    );
    assert!(durable_history.iter().any(|message| {
        message.covered_up_to().is_some()
            && message.role() == Role::User
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Objective: continue the fixture"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (reopened, _, _) =
        compaction_runtime_with_tool(root.path(), calls, observed_requests.clone(), None, None);
    let followup_task = TaskId::new();
    let followup_input = vec![Message::from_text(
        Role::System,
        "Continue the accepted source work.",
    )];
    reopened
        .create_task_with_input(
            project,
            followup_task,
            "continue after summary restart".into(),
            seat,
            followup_input,
        )
        .await
        .unwrap();
    reopened
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), followup_task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(1024),
            },
            vec![Message::from_text(
                Role::User,
                "continue the same conversation",
            )],
            None,
        )
        .await
        .unwrap();
    {
        let requests = observed_requests.lock().unwrap();
        let continuation = requests.last().unwrap();
        assert!(
            continuation
                .iter()
                .any(|message| message.covered_up_to().is_some())
        );
        assert!(!continuation.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::ToolResult(result)
                        if matches!(
                            result.outcome(),
                            hull_core::ToolOutcome::Success { content }
                                if content.iter().any(|part| {
                                    matches!(part, ContentBlock::Text { text } if text.chars().count() > 50_000)
                                })
                        )
                )
            })
        }));
    }
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// `ScriptedProvider` cannot count a request, like a ChatGPT sign-in.
#[tokio::test]
async fn reported_context_over_the_model_limit_compacts_without_a_provider_count() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        with_usage(
            tool_turn("call-1", "todo", serde_json::json!({"action": "read"})),
            1_040_000,
            100,
        ),
        text_turn("Objective: continue the fixture."),
        with_usage(text_turn("compacted answer"), 1_000, 10),
    ]));
    let (mut route, registration) = test_route_and_provider(provider.clone());
    route.model = "gpt-6-luna".into();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![registration],
    )
    .unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    generate_with_compaction_fixture(&runtime, project, seat, task)
        .await
        .unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 3, "tool call, summary, answer");
        assert!(requests[1].tools.is_empty(), "the summary has no tools");
        assert!(
            requests[2]
                .messages
                .iter()
                .any(|message| message.covered_up_to().is_some()),
            "the answer continues from the summary"
        );
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
