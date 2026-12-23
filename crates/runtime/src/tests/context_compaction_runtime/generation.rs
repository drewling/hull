use super::*;

#[tokio::test]
async fn public_generation_compacts_prompt_without_rewriting_durable_transcript() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls) =
        compaction_runtime_with_tool(root.path(), calls.clone(), observed_requests.clone(), None);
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
                matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary."))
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

    let (reopened, _) =
        compaction_runtime_with_tool(root.path(), calls, observed_requests.clone(), None);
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
            101_502,
            100,
        ),
        with_usage(
            tool_turn("call-2", "todo", serde_json::json!({"action": "read"})),
            500_000,
            100,
        ),
        with_usage(
            tool_turn("call-3", "todo", serde_json::json!({"action": "read"})),
            945_000,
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
        assert_eq!(requests.len(), 5, "three tool calls, summary, answer");
        assert!(
            requests[..3]
                .iter()
                .all(|request| !request.tools.is_empty())
        );
        assert!(requests[3].tools.is_empty(), "the summary has no tools");
        assert!(
            requests[4]
                .messages
                .iter()
                .any(|message| message.covered_up_to().is_some()),
            "the answer continues from the summary"
        );
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_generation_after_automatic_compaction_discards_prior_reading() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let (runtime, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        Arc::default(),
        CompactionProviderOptions {
            context_window_calls: Vec::new(),
            second_tool_call: None,
            transient_summary_call: None,
            fail_after_summary: true,
            saved_plan: None,
            plan_read_started: Arc::new(AtomicUsize::new(0)),
        },
    );
    let (project, seat, task, previous) =
        (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .request_seat_model_change(
            Some(project),
            seat,
            hull_core::SeatModelRoute::new("scripted-route").unwrap(),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: previous,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "scripted-route".into(),
                model: "gpt-6-luna".into(),
            })?;
            store.finish_run(previous, RunState::Completed, seat, None)?;
            store.record_usage(&hull_core::ResponseUsage {
                run: previous,
                attempt: AttemptId::FIRST,
                seat,
                project: Some(project),
                mission: None,
                model: "gpt-6-luna".into(),
                tokens: TokenUsage {
                    input: 7_000,
                    context_total: Some(7_000),
                    ..Default::default()
                },
                cost_microusd: None,
            })
        })
        .await
        .unwrap();
    assert!(
        runtime
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_some()
    );
    let next_task = TaskId::new();
    runtime
        .create_task(project, next_task, "inspect".into(), seat)
        .await
        .unwrap();
    let run = RunId::new();
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), next_task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(1024),
            },
            vec![Message::from_text(Role::User, "inspect the large output")],
            None,
        )
        .await;
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(
        runtime
            .load_transcript_history(run)
            .await
            .unwrap()
            .iter()
            .any(|message| message.covered_up_to().is_some())
    );
    assert!(runtime.context_usage(seat).is_none());
    assert!(
        runtime
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_none()
    );
}

/// The size reported before a restart decides the first message after it, with no request to
/// measure it: far from the limit the message goes straight out, near it the chat is summarized.
#[tokio::test]
async fn the_reported_size_from_before_a_restart_decides_the_first_message() {
    // The reply that came with the reading counts too.
    for (input, output, requests_sent) in
        [(20_000, 0, 1), (1_000_000, 0, 2), (20_000, 1_000_000, 2)]
    {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedProvider::new(if requests_sent == 1 {
            vec![text_turn("answer")]
        } else {
            vec![
                text_turn("Objective: continue the fixture."),
                text_turn("answer"),
            ]
        }));
        let (mut route, registration) = test_route_and_provider(provider.clone());
        route.model = "gpt-6-luna".into();
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![route],
            vec![registration],
        )
        .unwrap();
        let (project, seat, task, previous) =
            (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
        create_project_and_task(&runtime, project, seat, task).await;
        runtime
            .request_seat_model_change(
                Some(project),
                seat,
                hull_core::SeatModelRoute::new("scripted-route").unwrap(),
            )
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.begin_run(&hull_store::NewRun {
                    id: previous,
                    target: hull_core::RunTarget::Project { project, task },
                    seat,
                    route_id: "scripted-route".into(),
                    model: "gpt-6-luna".into(),
                })?;
                for message in [
                    Message::from_text(Role::User, "earlier request"),
                    Message::from_text(Role::Assistant, "earlier answer"),
                ] {
                    store.append_transcript(previous, AttemptId::FIRST, &message)?;
                }
                store.finish_run(previous, RunState::Completed, seat, None)?;
                store.record_usage(&hull_core::ResponseUsage {
                    run: previous,
                    attempt: AttemptId::FIRST,
                    seat,
                    project: Some(project),
                    mission: None,
                    model: "gpt-6-luna".into(),
                    tokens: TokenUsage {
                        input,
                        output,
                        context_total: Some(input),
                        ..Default::default()
                    },
                    cost_microusd: None,
                })
            })
            .await
            .unwrap();

        generate_with_compaction_fixture(&runtime, project, seat, task)
            .await
            .unwrap();

        provider.requests(|requests| assert_eq!(requests.len(), requests_sent, "{input} {output}"));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

/// Sizes are estimates, so a provider can refuse the summary request too; shorter ones are sent.
#[tokio::test]
async fn a_summary_refused_as_too_long_is_shortened_until_it_fits() {
    let root = tempfile::tempdir().unwrap();
    let too_long = || vec![Err(ProviderError::ContextWindowExceeded)];
    let earlier = |index: usize| {
        tool_turn(
            &format!("call-{index}"),
            "todo",
            serde_json::json!({"action": "read"}),
        )
    };
    let long = |index: usize| text_turn(&format!("answer {index} {}", "detail ".repeat(6_000)));
    let turns = 8;
    let mut script: Vec<_> = (1..=turns).flat_map(|i| [earlier(i), long(i)]).collect();
    script.extend([
        too_long(),
        too_long(),
        too_long(),
        text_turn("Objective: continue the fixture."),
        text_turn("compacted answer"),
    ]);
    let provider = Arc::new(ScriptedProvider::new(script));
    let runtime = test_runtime_with_model(root.path(), "gpt-6-luna", provider.clone(), Vec::new());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    for _ in 0..turns {
        generate_with_compaction_fixture(&runtime, project, seat, task)
            .await
            .unwrap();
    }
    // The next turn is refused, then two summaries, then a shorter one and the answer go out.
    generate_with_compaction_fixture(&runtime, project, seat, task)
        .await
        .unwrap();

    assert_eq!(provider.request_count(), 2 * turns + 5);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
