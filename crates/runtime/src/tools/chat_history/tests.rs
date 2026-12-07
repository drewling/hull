use super::*;
use hull_core::{AttemptId, Message, MessageId, RunId, RunState, RunTarget, TaskId, ToolCallId};
use hull_store::{CreateTaskWithInput, NewRun};
use serde_json::json;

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
    let input = runtime
        .write_task_execution_input_artifact(project, task, vec![duplicate.clone(), pinned])
        .await
        .unwrap();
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
