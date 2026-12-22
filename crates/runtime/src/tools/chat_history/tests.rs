use super::*;
use hull_core::{AttemptId, Message, MessageId, RunId, RunState, RunTarget, TaskId, ToolCallId};
use hull_store::{CreateTaskWithInput, NewRun};
use serde_json::{Value, json};

fn caller(project: Option<ProjectId>) -> hull_core::RunContext {
    hull_core::RunContext {
        run: RunId::new(),
        owner: SeatId::new(),
        target: project.map_or(RunTarget::Host, |project| RunTarget::Project {
            project,
            task: TaskId::new(),
        }),
    }
}

async fn page(runtime: &Runtime, project: Option<ProjectId>, arguments: Value) -> Value {
    let call = ToolCall::new(ToolCallId::new(), "search_chat_history", arguments).unwrap();
    let outcome = search(runtime, &caller(project), &call).await;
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
    let duplicate = Message::from_text(Role::User, "Kelvin_100% transcript");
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
                        super::super::tool_success(format!(
                            "Kelvin_100% tool result token_count:42 {} end",
                            "x".repeat(5_000)
                        )),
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

    let call = ToolCall::new(
        ToolCallId::new(),
        "search_chat_history",
        json!({"run_id": run, "sequence": 2}),
    )
    .unwrap();
    let caller = hull_core::RunContext {
        run,
        owner: seat,
        target: RunTarget::Project { project, task },
    };
    let outcome = search(&runtime, &caller, &call).await;
    assert!(
        matches!(outcome, ToolOutcome::Success { ref content } if format!("{content:?}").contains("Kelvin_100% tool result"))
    );
    let ToolOutcome::Success { content } = outcome else {
        panic!("result read failed")
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected text")
    };
    let first: Value = serde_json::from_str(text).unwrap();
    assert!(first["text"].as_str().unwrap().contains("token_count:42"));
    assert_eq!(first["next_offset"], 4000);
    let next = ToolCall::new(
        ToolCallId::new(),
        "search_chat_history",
        json!({"run_id":run, "sequence":2, "offset": first["next_offset"]}),
    )
    .unwrap();
    let ToolOutcome::Success { content } = search(&runtime, &caller, &next).await else {
        panic!("next page failed")
    };
    assert!(format!("{content:?}").contains("end"));
    let other = hull_core::RunContext {
        owner: SeatId::new(),
        ..caller
    };
    assert!(matches!(
        search(&runtime, &other, &call).await,
        ToolOutcome::Error { .. }
    ));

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
async fn search_skips_empty_batches_and_removed_seats_without_hiding_a_later_match() {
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
    runtime
        .store_call(move |store| {
            store.create_task_with_input(CreateTaskWithInput {
                project,
                task,
                owner: seat,
                title: "test".into(),
                input: vec![Message::from_text(Role::User, "start")],
            })?;
            store.begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            for _ in 0..super::SCAN_RECORDS * u16::from(super::SCAN_BATCHES) {
                store.append_transcript(
                    run,
                    AttemptId::FIRST,
                    &Message::from_text(Role::Assistant, "older empty history"),
                )?;
            }
            for index in 0..51 {
                store.append_transcript(
                    run,
                    AttemptId::FIRST,
                    &Message::from_text(Role::Assistant, format!("needle {index}")),
                )?;
            }
            // A removed seat's chat between pages must neither match nor end the history early.
            let (removed, removed_run, removed_task) = (SeatId::new(), RunId::new(), TaskId::new());
            store.create_seat(project, removed, "Removed", "builder")?;
            store.create_task_with_input(CreateTaskWithInput {
                project,
                task: removed_task,
                owner: removed,
                title: "removed".into(),
                input: vec![Message::from_text(Role::User, "needle removed input")],
            })?;
            store.begin_run(&NewRun {
                id: removed_run,
                target: RunTarget::Project {
                    project,
                    task: removed_task,
                },
                seat: removed,
                route_id: "route".into(),
                model: "model".into(),
            })?;
            for _ in 0..super::SCAN_RECORDS * 2 {
                store.append_transcript(
                    removed_run,
                    AttemptId::FIRST,
                    &Message::from_text(Role::Assistant, "needle removed"),
                )?;
            }
            store.finish_run(removed_run, RunState::Completed, removed, None)?;
            store.remove_seat_for_run_owner(project, removed, run, seat, || false)?;
            for _ in 0..super::SCAN_RECORDS * 3 {
                store.append_transcript(
                    run,
                    AttemptId::FIRST,
                    &Message::from_text(Role::Assistant, "empty batch"),
                )?;
            }
            store.finish_run(run, RunState::Completed, seat, None)
        })
        .await
        .unwrap();

    let first = page(&runtime, Some(project), json!({"query":"needle"})).await;
    assert_eq!(first["matches"].as_array().unwrap().len(), 50);
    let second = page(
        &runtime,
        None,
        json!({"query":"needle","cursor":first["next_cursor"]}),
    )
    .await;
    assert_eq!(second["matches"].as_array().unwrap().len(), 1);
    assert!(second["next_cursor"].is_string());
    let matches: Vec<_> = first["matches"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["matches"].as_array().unwrap())
        .map(|value| value["text"].as_str().unwrap())
        .collect();
    assert_eq!(matches.len(), 51);
    assert_eq!(
        matches
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        51
    );

    let find = runtime
        .search_chat_history(Some(project), Some(seat), "needle 0".into(), None)
        .await
        .unwrap();
    assert_eq!(find.matches.len(), 1);
    let missing = page(&runtime, Some(project), json!({"query":"missing"})).await;
    assert!(missing["matches"].as_array().unwrap().is_empty());
    assert!(missing["next_cursor"].is_string());
    let end = page(
        &runtime,
        Some(project),
        json!({"query":"missing","cursor":missing["next_cursor"]}),
    )
    .await;
    assert!(end["matches"].as_array().unwrap().is_empty());
    assert!(end["next_cursor"].is_null());
}

#[tokio::test]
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
                input: vec![Message::from_text(Role::User, "Read the file")],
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
    for (project_caller, id) in [(Some(other), run), (Some(project), RunId::new())] {
        let call = ToolCall::new(
            ToolCallId::new(),
            "search_chat_history",
            json!({"run_id": id}),
        )
        .unwrap();
        assert!(matches!(
            search(&runtime, &caller(project_caller), &call).await,
            ToolOutcome::Error { .. }
        ));
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.ok();
}
