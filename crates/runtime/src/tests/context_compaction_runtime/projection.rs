use super::*;
use hull_core::{AttemptId, MessageId, ProjectId, RunId, RunState, SeatId, TaskId};

#[tokio::test]
async fn runtime_falls_back_when_projection_target_is_filtered_from_prompt_history() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: calls.clone(),
            observed_requests: observed_requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    persist_history_with_filtered_target(&runtime, project, seat, task).await;

    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((hull_core::Scope::new(project, None, None).unwrap(), task)),
                route: hull_providers::RouteId::from("scripted-route"),
                max_output_tokens: Some(32),
            },
            vec![user_message("Continue the conversation.")],
            None,
        )
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(observed_requests.lock().unwrap()[0].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Uncovered earlier conversation"))
        })
    }));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

async fn persist_history_with_filtered_target(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    persist_completed_run(
        runtime,
        project,
        seat,
        task,
        vec![user_message(
            "Uncovered earlier conversation must remain available.",
        )],
    )
    .await;
    let target = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hull instruction warning: test fixture warning".into(),
        }],
    );
    let summary = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Summary that cannot replace the filtered target.".into(),
        }],
    )
    .with_covered_up_to(target.id());
    persist_completed_run(
        runtime,
        project,
        seat,
        task,
        vec![
            target,
            summary,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Uncovered latest-run suffix.".into(),
                }],
            ),
        ],
    )
    .await;
}

fn user_message(text: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

async fn persist_completed_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    messages: Vec<Message>,
) {
    let run = RunId::new();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "scripted-route".to_owned(),
                model: "test-model".to_owned(),
            })?;
            Ok(())
        })
        .await
        .unwrap();
    for message in messages {
        runtime
            .persist_transcript(run, AttemptId::FIRST, message)
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.finish_run(run, RunState::Completed, seat, None)?;
            Ok(())
        })
        .await
        .unwrap();
}
