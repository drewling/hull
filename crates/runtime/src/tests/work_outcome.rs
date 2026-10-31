use super::*;

struct LandingRequestProbe {
    inner: ConfigurableToolProvider,
    landing_tools_empty: Arc<AtomicBool>,
}

impl Provider for LandingRequestProbe {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability {
        self.inner.capabilities(route)
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        if self.inner.calls.load(Ordering::SeqCst) > 0 {
            self.landing_tools_empty
                .store(request.tools().is_empty(), Ordering::SeqCst);
        }
        self.inner.stream(request, cancellation)
    }
}

#[tokio::test]
async fn completion_tool_settles_effect_and_finishes_run_before_restart() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let saw_result = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let landing_tools_empty = Arc::new(AtomicBool::new(false));
    let arguments = serde_json::json!({"result": "Recorded explicit completion", "evidence": []});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(LandingRequestProbe {
            inner: ConfigurableToolProvider {
                calls: calls.clone(),
                saw_tool_result: saw_result.clone(),
                fragment: serde_json::to_string(&arguments).unwrap(),
                arguments,
            },
            landing_tools_empty: landing_tools_empty.clone(),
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
    let generation_command_id = CommandId::new();
    let generation_attempt = AttemptId::new();
    let user_message_id = MessageId::new();
    let generation_result = runtime
        .submit(generate_command(
            generation_command_id,
            run,
            generation_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            user_message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await;
    if let Err(error) = generation_result {
        let run_record = runtime.run_record(project, run).await;
        let work = runtime.work_snapshot(project, task, 16).await;
        panic!("generation failed: {error:?}; run={run_record:?}; work={work:?}");
    }
    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let completion = snapshot.completion.unwrap();
    assert_eq!(completion.result, "Recorded explicit completion");
    assert_eq!(completion.actor, hull_core::Actor::Seat(seat));
    assert!(!completion.accepted);
    assert_eq!(completion.evidence, [] as [hull_core::ArtifactRef; 0]);
    assert!(saw_result.load(Ordering::SeqCst));
    assert!(landing_tools_empty.load(Ordering::SeqCst));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::Assistant
            && message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::Text { text } if text == "done"))
    }));
    assert_eq!(
        runtime
            .run_record(project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    runtime
        .submit(generate_command(
            generation_command_id,
            run,
            generation_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            user_message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.completion, Some(completion));
}
