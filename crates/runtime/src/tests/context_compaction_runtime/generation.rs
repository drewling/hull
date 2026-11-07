use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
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
        false,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "automatic-compaction-history".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "compaction-worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let source_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "inspect the large output and finish".into(),
        }],
    );
    let source_input = runtime
        .write_task_execution_input_artifact(project, task, vec![source_message.clone()])
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "inspect the large output and finish".into(),
            queue_item: None,
            owner: seat,
            input: source_input,
        })
        .await
        .unwrap();
    let source_id = source_message.id();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![source_message],
            effort: None,
            max_output_tokens: Some(1024),
        })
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

    let transcript_path =
        transcript_path_for_run(&runtime, project, run, Path::new(root.path())).await;
    let transcript: Message = serde_json::from_slice(&fs::read(transcript_path).unwrap()).unwrap();
    assert!(!transcript.content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
    }));
    assert!(durable_history.iter().any(|message| {
        message.covered_up_to().is_some()
            && message.role() == Role::User
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Objective: continue the fixture"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (reopened, _, _) = compaction_runtime_with_tool(
        root.path(),
        calls,
        observed_requests.clone(),
        None,
        None,
        false,
    );
    let followup_task = TaskId::new();
    let followup_input = reopened
        .write_task_execution_input_artifact(
            project,
            followup_task,
            vec![Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: "Continue the accepted source work.".into(),
                }],
            )],
        )
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task: followup_task,
            title: "continue after summary restart".into(),
            queue_item: None,
            owner: seat,
            input: followup_input,
        })
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: followup_task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue the same conversation".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn saved_plan_ids_and_statuses_are_reloaded_after_compaction_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let plan_read_started = Arc::new(AtomicUsize::new(0));
    let items = vec![
        TodoItem {
            id: TodoItemId::new(),
            title: "retain the exact active item".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "keep the next item pending".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        },
    ];
    let (runtime, tool_calls, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        CompactionProviderOptions {
            context_window_call: None,
            fixed_input_tokens: None,
            context_window_after_tool_start: false,
            saved_plan: Some(items.clone()),
            plan_read_started: plan_read_started.clone(),
        },
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    generate_with_compaction_fixture(&runtime, project, seat, task)
        .await
        .unwrap();

    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    let plan_before_restart = runtime
        .store_call(move |store| {
            store.get_seat_todo_plan(hull_core::Actor::Seat(seat), &[], project, seat)
        })
        .await
        .unwrap();
    assert_eq!(plan_before_restart.items, items);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (reopened, _, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        CompactionProviderOptions {
            context_window_call: None,
            fixed_input_tokens: None,
            context_window_after_tool_start: false,
            saved_plan: Some(items.clone()),
            plan_read_started,
        },
    );
    let plan_after_restart = reopened
        .store_call(move |store| {
            store.get_seat_todo_plan(hull_core::Actor::Seat(seat), &[], project, seat)
        })
        .await
        .unwrap();
    assert_eq!(plan_after_restart.items, items);
    let request_start = observed_requests.lock().unwrap().len();
    let verify_task = TaskId::new();
    reopened
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: verify_task,
            title: "verify the saved plan after restart".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: verify_task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "verify saved plan after restart".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();

    {
        let requests = observed_requests.lock().unwrap();
        let reopened_dispatch = requests[request_start..]
            .iter()
            .find(|request| {
                request.iter().any(|message| {
                    message.role() == Role::User
                        && message.content().iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text == "verify saved plan after restart")
                        })
                })
            })
            .expect("the reopened provider dispatch includes the current user prompt");
        let saved_plan_nudges = reopened_dispatch
            .iter()
            .filter(|message| {
                message.role() == Role::System
                    && message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.starts_with("The saved work plan is at Store revision "))
                    })
            })
            .collect::<Vec<_>>();
        assert_eq!(saved_plan_nudges.len(), 1);
        let nudge_text = saved_plan_nudges[0]
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            })
            .expect("the saved-plan nudge contains text");
        assert!(nudge_text.contains(&format!("Store revision {}", plan_after_restart.revision)));
        assert!(nudge_text.contains(&format!(
            "- active [id={}]: {:?}",
            items[0].id, items[0].title
        )));
        assert!(nudge_text.contains(&format!(
            "- pending [id={}]: {:?}",
            items[1].id, items[1].title
        )));
    }

    let readback = observed_requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|messages| messages.iter())
        .flat_map(Message::content)
        .find_map(|block| {
            let ContentBlock::ToolResult(result) = block else {
                return None;
            };
            let hull_core::ToolOutcome::Success { content } = result.outcome() else {
                return None;
            };
            content.iter().find_map(|part| match part {
                ContentBlock::Text { text } if text.contains("retain the exact active item") => {
                    Some(text.clone())
                }
                _ => None,
            })
        })
        .expect("the restarted provider request includes the Store-backed todo read");
    assert!(readback.contains(&items[0].id.to_string()));
    assert!(readback.contains(&items[1].id.to_string()));
    assert!(readback.contains("in_progress"));
    assert!(readback.contains("pending"));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn automatic_compaction_decline_preserves_generation_without_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests,
        None,
        None,
        false,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "inspect the large output and finish".into(),
        }],
    );
    let run = RunId::new();
    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![source_message],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await;

    assert!(
        result.is_ok(),
        "automatic compaction decline preserves generation"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "proposal, summary, fallback"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    let references = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(references, Vec::new());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime(root.path());
    let reopened_references = reopened
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(reopened_references, Vec::new());
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
