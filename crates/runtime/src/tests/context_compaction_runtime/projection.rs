use super::*;
use hull_core::{AttemptId, ProjectId, RunId, RunState, SeatId, TaskId};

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
    let target = Message::from_text(
        Role::System,
        "Hull instruction warning: test fixture warning",
    )
    .with_diagnostic(hull_core::MessageDiagnostic::InstructionWarning);
    let summary = Message::from_text(
        Role::System,
        "Summary that cannot replace the filtered target.",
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
            Message::from_text(Role::Assistant, "Uncovered latest-run suffix."),
        ],
    )
    .await;
}

fn user_message(text: &str) -> Message {
    Message::from_text(Role::User, text.to_owned())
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

#[tokio::test]
async fn assistant_message_survives_missing_working_directory() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            observed_requests: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .create_project(project, "Project".into(), project_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })
        })
        .await
        .unwrap();
    std::fs::remove_dir_all(&project_root).unwrap();
    runtime
        .persist_transcript(
            run,
            AttemptId::FIRST,
            Message::from_text(Role::Assistant, "saved"),
        )
        .await
        .unwrap();
    let rows = runtime
        .store_call(move |store| store.transcripts_for_run(run))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(&rows[0].message.content()[0], ContentBlock::Text { text } if text == "saved")
    );
    assert!(rows[0].message.path_context().is_none());
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
