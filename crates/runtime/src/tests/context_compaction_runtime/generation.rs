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
    let (runtime, _, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        Arc::default(),
        CompactionProviderOptions {
            context_window_calls: Vec::new(),
            second_tool_call: None,
            transient_summary_call: None,
            fail_after_summary: true,
            fixed_input_tokens: None,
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
                model: "test-model".into(),
            })?;
            store.finish_run(previous, RunState::Completed, seat, None)?;
            store.record_usage(&hull_core::ResponseUsage {
                run: previous,
                attempt: AttemptId::FIRST,
                seat,
                project: Some(project),
                mission: None,
                model: "test-model".into(),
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

#[tokio::test]
async fn stalled_count_is_skipped_with_room_and_cancellable_when_needed() {
    let root = tempfile::tempdir().unwrap();
    let counted_requests = Arc::new(Mutex::new(Vec::new()));
    let count_mode = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(CountingCompactionProvider {
        calls: Arc::default(),
        count_mode: count_mode.clone(),
        observed_requests: Arc::default(),
        counted_requests: counted_requests.clone(),
        options: CompactionProviderOptions {
            context_window_calls: Vec::new(),
            second_tool_call: None,
            transient_summary_call: None,
            fail_after_summary: false,
            fixed_input_tokens: None,
            saved_plan: None,
            plan_read_started: Arc::new(AtomicUsize::new(0)),
        },
    });
    let (mut route, registration) = test_route_and_provider(provider);
    route.model = "gpt-6-luna".into();
    let mut other = route.clone();
    other.id = RouteId::from("other");
    other.model = "gpt-6-astra".into();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route, other],
        vec![registration],
    )
    .unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .request_seat_model_change(
            Some(project),
            seat,
            hull_core::SeatModelRoute::new("scripted-route").unwrap(),
        )
        .await
        .unwrap();
    count_mode.store(3, Ordering::SeqCst);
    let generate = |run, route: &'static str, input: ContentBlock| {
        runtime.generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from(route),
                max_output_tokens: Some(1024),
            },
            vec![Message::new(MessageId::new(), Role::User, vec![input])],
            None,
        )
    };
    let deadline = std::time::Duration::from_secs(10);
    // The empty reading uses the full request bound; the matching 205k-token reading then skips
    // a stalled count for another small turn in the 1M-token model, with an image or without.
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 8)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let artifact = runtime
        .write_image_attachment(png.into_inner(), "image/png".into())
        .await
        .unwrap();
    let text = |text: String| ContentBlock::Text { text };
    for input in [
        text("fresh request".to_owned()),
        text("another fresh request".to_owned()),
        ContentBlock::Image { artifact },
        text("a request after the image".to_owned()),
    ] {
        tokio::time::timeout(deadline, generate(RunId::new(), "scripted-route", input))
            .await
            .unwrap()
            .unwrap();
    }
    assert!(counted_requests.lock().unwrap().is_empty());
    // Dense text can use one token per byte: count it even when the usual four-byte estimate and
    // matching prior reading are both below half the compaction target. A short follow-up needs a count
    // too when an interrupted turn saved such text after that reading.
    let dense = "x".repeat(950_000);
    for (route, input, interrupted) in [
        ("scripted-route", dense.clone(), None),
        ("other", dense.clone(), None),
        (
            "scripted-route",
            "continue".to_owned(),
            Some(Message::from_text(Role::User, dense)),
        ),
    ] {
        if let Some(message) = interrupted {
            let run = RunId::new();
            runtime
                .store_call(move |store| {
                    store.begin_run(&hull_store::NewRun {
                        id: run,
                        target: hull_core::RunTarget::Project { project, task },
                        seat,
                        route_id: "scripted-route".into(),
                        model: "gpt-6-luna".into(),
                    })?;
                    store.append_transcript(run, AttemptId::FIRST, &message)?;
                    store.finish_run(run, RunState::Interrupted, seat, None)
                })
                .await
                .unwrap();
        }
        let run = RunId::new();
        let stop = async {
            while counted_requests.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            runtime.cancel(run).await.unwrap();
            counted_requests.lock().unwrap().clear();
        };
        let (result, ()) = tokio::time::timeout(deadline, async {
            tokio::join!(generate(run, route, text(input)), stop)
        })
        .await
        .unwrap();
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
