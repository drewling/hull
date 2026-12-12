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
    .with_sender_label("Lead".into());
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
