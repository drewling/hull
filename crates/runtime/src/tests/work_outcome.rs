use super::*;

#[tokio::test]
async fn completion_tool_settles_effect_and_finishes_run_before_restart() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let saw_result = Arc::new(AtomicBool::new(false));
    let arguments = serde_json::json!({"result": "Recorded explicit completion", "evidence": []});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            saw_tool_result: saw_result.clone(),
            fragment: serde_json::to_string(&arguments).unwrap(),
            arguments,
        }),
        vec![ToolRegistration::project_complete_work(project)],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Completion tool".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Explicit task completion".into(),
                outcome: "An attributed recorded result".into(),
                done_condition: "Declare the result".into(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Complete the work explicitly",
            Some(64),
        ))
        .await
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let completion = snapshot.completion.unwrap();
    assert_eq!(completion.result, "Recorded explicit completion");
    assert_eq!(completion.actor, hull_core::Actor::Seat(seat));
    assert!(!completion.accepted);
    assert_eq!(completion.evidence, [] as [hull_core::ArtifactRef; 0]);
    assert!(saw_result.load(Ordering::SeqCst));
    assert_eq!(
        runtime
            .run_record(project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.completion, Some(completion));
}
