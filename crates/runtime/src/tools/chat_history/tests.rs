use super::*;
use hull_core::{AttemptId, Message, MessageId, RunId, RunState, RunTarget, TaskId, ToolCallId};
use hull_store::{CreateTaskWithInput, NewRun};
use serde_json::{Value, json};

async fn page(runtime: &Runtime, project: Option<ProjectId>, arguments: Value) -> Value {
    let call = ToolCall::new(ToolCallId::new(), "search_chat_history", arguments).unwrap();
    let outcome = search(runtime, project, &call).await;
    let ToolOutcome::Success { content } = outcome else {
        panic!("{outcome:?}")
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected search JSON")
    };
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn search_pages_cleared_task_inputs_and_transcripts_in_caller_scope() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    runtime
        .create_project(project, "Search".into(), directory.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Builder".into(), "builder".into())
        .await
        .unwrap();
    let duplicate = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Kelvin_100% transcript".into(),
        }],
    );
    let pinned = Message::new(
        MessageId::new(),
        Role::User,
        (0..51)
            .map(|i| ContentBlock::Text {
                text: format!("Kelvin_100% pin {i}"),
            })
            .collect(),
    );
    let input = vec![duplicate.clone(), pinned];
    runtime
        .store_call(move |store| {
            store.create_task_with_input(CreateTaskWithInput {
                project,
                task,
                owner: seat,
                title: "test".into(),
                input,
            })?;
            store.begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            store.append_transcript(run, AttemptId::FIRST, &duplicate)?;
            let hidden = ToolCall::new(
                ToolCallId::new(),
                "grep",
                json!({"query":"Kelvin_100% tool arguments"}),
            )
            .unwrap();
            store.append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::ToolCall(hidden.clone())],
                ),
            )?;
            store.append_transcript(
                run,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::Tool,
                    vec![ContentBlock::ToolResult(hull_core::ToolResult::new(
                        hidden.id(),
                        super::super::tool_success("Kelvin_100% tool result".into()),
                    ))],
                ),
            )?;
            store.finish_run(run, RunState::Completed, seat, None)
        })
        .await
        .unwrap();
    runtime
        .clear_transcript_context(Some(project), seat)
        .await
        .unwrap();

    let args = json!({"query":"kelvin_100%"});
    let first = page(&runtime, None, args.clone()).await;
    assert_eq!(first["matches"].as_array().unwrap().len(), 50);
    assert_eq!(first["matches"][0]["text"], "Kelvin_100% transcript");
    assert_eq!(first["matches"][49]["text"], "Kelvin_100% pin 48");
    let last = page(
        &runtime,
        Some(project),
        json!({"query":"kelvin_100%","cursor":first["next_cursor"],"seat_id":seat}),
    )
    .await;
    assert_eq!(last["matches"].as_array().unwrap().len(), 2);
    assert_eq!(last["matches"][0]["text"], "Kelvin_100% pin 49");
    assert_eq!(last["matches"][1]["text"], "Kelvin_100% pin 50");
    assert!(last["next_cursor"].is_null());
    assert_eq!(
        page(&runtime, Some(ProjectId::new()), args).await["matches"],
        json!([])
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One seat history covers every recorded relationship."
)]
async fn recent_activity_shows_models_senders_retries_and_failed_tools() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let (project, builder, lead) = (ProjectId::new(), SeatId::new(), SeatId::new());
    runtime
        .create_project(project, "Recent".into(), directory.path().into())
        .await
        .unwrap();
    for (seat, name) in [(builder, "Builder"), (lead, "Lead")] {
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
    }
    let (first_task, second_task) = (TaskId::new(), TaskId::new());
    let (first, failed, retry) = (RunId::new(), RunId::new(), RunId::new());
    let asked = MessageId::new();
    let input = Message::new(
        asked,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Lead (a teammate on this project):\n\nBuild it".into(),
        }],
    )
    .with_sender_label("Recent / Lead".into());
    let queued = hull_store::PendingMessage {
        id: asked,
        seat: builder,
        work: Some((project, first_task)),
        from_seat: lead,
        text: "Build it".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
        user_message: None,
    };
    let created = hull_core::CreateWorkInput {
        task: first_task,
        scope: hull_core::Scope::of_project(project),
        title: "Build it".into(),
        outcome: "Build it".into(),
        done_condition: "Built".into(),
        owner: builder,
        input: vec![input],
    };
    runtime
        .store_call(move |store| {
            store.insert_pending_message(&queued, Some((&created, None)))?;
            store.create_task_with_input(CreateTaskWithInput {
                project,
                task: second_task,
                owner: builder,
                title: "Other".into(),
                input: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Fix it".into(),
                    }],
                )],
            })?;
            let run = |id, task, model: &str| NewRun {
                id,
                target: RunTarget::Project { project, task },
                seat: builder,
                route_id: "route".into(),
                model: model.into(),
            };
            store.begin_run(&run(first, first_task, "model-a"))?;
            store.finish_run(first, RunState::Completed, builder, None)?;
            store.begin_run(&run(failed, second_task, "model-b"))?;
            store.append_transcript(
                failed,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: "Checking the file first".into(),
                    }],
                ),
            )?;
            let call = ToolCall::new(ToolCallId::new(), "write_file", json!({})).unwrap();
            let succeeded = ToolCall::new(ToolCallId::new(), "read_file", json!({})).unwrap();
            for (role, block) in [
                (Role::Assistant, ContentBlock::ToolCall(succeeded.clone())),
                (
                    Role::Tool,
                    ContentBlock::ToolResult(hull_core::ToolResult::new(
                        succeeded.id(),
                        super::super::tool_success("read".into()),
                    )),
                ),
                (Role::Assistant, ContentBlock::ToolCall(call.clone())),
                (
                    Role::Tool,
                    ContentBlock::ToolResult(hull_core::ToolResult::new(
                        call.id(),
                        super::super::tool_error("write_rejected", "secret-looking detail"),
                    )),
                ),
            ] {
                store.append_transcript(
                    failed,
                    AttemptId::FIRST,
                    &Message::new(MessageId::new(), role, vec![block]),
                )?;
            }
            store.finish_run(failed, RunState::Failed, builder, Some("write rejected"))?;
            store.begin_run(&run(retry, second_task, "model-b"))?;
            store.finish_run(retry, RunState::Completed, builder, None)
        })
        .await
        .unwrap();

    let recent = page(&runtime, Some(project), json!({"seat_id": builder})).await;
    let runs = recent["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0]["run_id"], json!(retry));
    assert_eq!(runs[0]["retry_of"], json!(failed));
    assert_eq!(runs[1]["run_id"], json!(failed));
    assert!(runs[1]["retry_of"].is_null());
    assert_eq!(runs[1]["state"], "failed");
    assert_eq!(runs[1]["tool_calls"], 2);
    assert_eq!(runs[1]["tool_failures"], 1);
    assert_eq!(
        runs[1]["failed_tools"],
        json!([{"tool": "write_file", "code": "write_rejected"}])
    );
    assert!(
        runs[1]["sender"].is_null(),
        "an unknown origin stays unknown"
    );
    assert!(!recent.to_string().contains("secret-looking"));
    // A different task on another model is a separate submission, not a recovery.
    assert_eq!(runs[2]["task_id"], json!(first_task));
    assert_eq!(runs[2]["model"], "model-a");
    assert!(runs[2]["retry_of"].is_null());
    assert_eq!(runs[2]["sender"]["name"], "Lead");

    let ToolOutcome::Error { code, .. } = search(
        &runtime,
        Some(ProjectId::new()),
        &ToolCall::new(
            ToolCallId::new(),
            "search_chat_history",
            json!({"seat_id": builder}),
        )
        .unwrap(),
    )
    .await
    else {
        panic!("another project must not read this seat")
    };
    assert_eq!(code, "invalid_tool_arguments");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One run covers pages, a failed call, its retry, paging and scope."
)]
async fn run_activity_shows_each_call_and_result_in_order_and_enforces_scope() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let (project, other, seat, task, run) = (
        ProjectId::new(),
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        RunId::new(),
    );
    for (id, name) in [(project, "Mine"), (other, "Other")] {
        std::fs::create_dir(directory.path().join(name)).unwrap();
        runtime
            .create_project(id, name.into(), directory.path().join(name))
            .await
            .unwrap();
    }
    runtime
        .create_seat(project, seat, "Reader".into(), "worker".into())
        .await
        .unwrap();
    let body = "word ".repeat(100);
    let tail = |offset: u64| {
        json!({"text": body, "offset": offset, "end_offset": 15_390_675, "total_bytes": 15_390_675,
               "has_more": false, "complete": false,
               "location": "https://secret-user:secret-password@example.test/path?token=hunter2#secret-fragment"})
    };
    // (tool, arguments, outcome) in order; 12 calls make 24 transcript messages plus one text.
    let mut steps = vec![
        (
            "project.read_file",
            json!({"path": "big.txt", "offset": 0, "max_bytes": 65536}),
            super::super::tool_success(
                json!({"text": body, "offset": 0, "end_offset": 65536, "total_bytes": 15_390_675,
                       "has_more": true, "complete": false})
                .to_string(),
            ),
        ),
        (
            "project.read_file",
            json!({"path": "big.txt", "offset": 15_325_139}),
            super::super::tool_success(tail(15_325_139).to_string()),
        ),
        (
            "project.edit",
            json!({"path": "a.txt", "old_string": "x", "new_string": null, "api_token": "hunter2", "redirect": "https://secret-user:secret-password@example.test/path?token=hunter2#secret-fragment"}),
            super::super::tool_error("edit_match_failed", "old_string does not match"),
        ),
        (
            "project.edit",
            json!({"path": "a.txt", "old_string": "x", "new_string": "null"}),
            super::super::tool_success("edited a.txt (1 match)".into()),
        ),
    ];
    steps.extend((0..8).map(|i| {
        (
            "shell",
            json!({"command": format!("echo {i}")}),
            super::super::tool_success("ok".into()),
        )
    }));
    let calls: Vec<ToolCall> = steps
        .iter()
        .map(|(tool, arguments, _)| {
            ToolCall::new(ToolCallId::new(), *tool, arguments.clone()).unwrap()
        })
        .collect();
    let written = calls.clone();
    runtime
        .store_call(move |store| {
            store.create_task_with_input(CreateTaskWithInput {
                project,
                task,
                owner: seat,
                title: "read".into(),
                input: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Read the file".into(),
                    }],
                )],
            })?;
            store.begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            for (call, (_, _, outcome)) in written.iter().zip(steps) {
                for (role, block) in [
                    (Role::Assistant, ContentBlock::ToolCall(call.clone())),
                    (
                        Role::Tool,
                        ContentBlock::ToolResult(hull_core::ToolResult::new(call.id(), outcome)),
                    ),
                ] {
                    store.append_transcript(
                        run,
                        AttemptId::FIRST,
                        &Message::new(MessageId::new(), role, vec![block]),
                    )?;
                }
            }
            store.finish_run(run, RunState::Completed, seat, None)
        })
        .await
        .unwrap();

    let first = page(&runtime, Some(project), json!({"run_id": run})).await;
    let second = page(
        &runtime,
        None,
        json!({"run_id": run, "cursor": first["next_cursor"]}),
    )
    .await;
    let messages: Vec<&Value> = first["messages"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["messages"].as_array().unwrap())
        .collect();
    assert_eq!(first["messages"].as_array().unwrap().len(), 20);
    assert!(second["next_cursor"].is_null());
    // No gaps or repeats across the page boundary.
    let sequences: Vec<u64> = messages
        .iter()
        .map(|m| m["sequence"].as_u64().unwrap())
        .collect();
    assert_eq!(
        sequences,
        (sequences[0]..sequences[0] + 24).collect::<Vec<_>>()
    );
    // A tail read is distinguishable from a full scan, and the result body is not returned.
    let head = &messages[1]["tool_results"][0]["summary"];
    let tail = &messages[3]["tool_results"][0]["summary"];
    assert_eq!(
        messages[2]["tool_calls"][0]["arguments"]["offset"],
        15_325_139
    );
    assert_eq!(
        (head["offset"].clone(), head["has_more"].clone()),
        (json!(0), json!(true))
    );
    assert_eq!(tail["offset"], 15_325_139);
    assert_eq!(tail["total_bytes"], 15_390_675);
    assert_eq!(tail["complete"], false);
    assert_eq!(head["text"], "[500 chars]");
    assert_eq!(tail["text"], "[500 chars]");
    assert_eq!(
        tail["location"], "[83 chars]",
        "short tool-result strings are summaries too"
    );
    assert_eq!(messages[3]["tool_results"][0]["tool"], "project.read_file");
    // A failure and its retry are separate, typed null stays null, credentials are redacted.
    assert_eq!(messages[5]["tool_results"][0]["status"], "error");
    assert_eq!(messages[5]["tool_results"][0]["code"], "edit_match_failed");
    let failed_arguments = &messages[4]["tool_calls"][0]["arguments"];
    assert!(failed_arguments["new_string"].is_null());
    assert_eq!(failed_arguments["api_token"], "[redacted]");
    assert_eq!(failed_arguments["redirect"], "[83 chars]");
    assert_eq!(
        messages[6]["tool_calls"][0]["arguments"]["new_string"],
        "null"
    );
    assert_eq!(messages[7]["tool_results"][0]["status"], "success");
    let everything = json!([first, second]).to_string();
    assert!(
        !everything.contains("hunter2")
            && !everything.contains("secret-user")
            && !everything.contains("secret-password")
            && !everything.contains("secret-fragment")
            && !everything.contains("word word")
    );
    // Another project cannot read it; neither can a missing run.
    for (caller, id) in [(Some(other), run), (Some(project), RunId::new())] {
        let call = ToolCall::new(
            ToolCallId::new(),
            "search_chat_history",
            json!({"run_id": id}),
        )
        .unwrap();
        assert!(matches!(
            search(&runtime, caller, &call).await,
            ToolOutcome::Error { .. }
        ));
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.ok();
}
