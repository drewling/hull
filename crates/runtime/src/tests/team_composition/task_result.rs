use super::*;

struct GatedToolProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

struct GatedAnswerProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
    answer: String,
}

impl Provider for GatedToolProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            let events = stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

impl Provider for GatedAnswerProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        let answer = self.answer.clone();
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            let events = [
                Ok(ProviderEvent::TextDelta(answer)),
                Ok(ProviderEvent::Completed),
            ];
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

struct TaskResultFixture {
    project: ProjectId,
    lead: SeatId,
    worker: SeatId,
    worker_task: TaskId,
    worker_auth_task: TaskId,
    large_result_task: TaskId,
    lead_task: TaskId,
    worker_run: RunId,
}

async fn prepare_fixture(root: &std::path::Path) -> TaskResultFixture {
    let fixture = TaskResultFixture {
        project: ProjectId::new(),
        lead: SeatId::new(),
        worker: SeatId::new(),
        worker_task: TaskId::new(),
        worker_auth_task: TaskId::new(),
        large_result_task: TaskId::new(),
        lead_task: TaskId::new(),
        worker_run: RunId::new(),
    };
    let store = Store::open(root.join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), fixture.project, "Task result visibility")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), fixture.project, fixture.lead)
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            fixture.project,
            fixture.worker,
            "Worker",
            "worker",
        )
        .unwrap();
    drop(store);

    let runtime = test_runtime_with(root, Arc::new(ScriptedProvider { calls: None }));
    for (task, owner, title) in [
        (
            fixture.worker_task,
            fixture.worker,
            "Return the worker result",
        ),
        (
            fixture.worker_auth_task,
            fixture.worker,
            "Check worker authorization",
        ),
        (
            fixture.large_result_task,
            fixture.worker,
            "Return a large worker result",
        ),
        (fixture.lead_task, fixture.lead, "Read the worker result"),
    ] {
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project: fixture.project,
                task,
                title: title.into(),
                queue_item: QueueItemId::new(),
                owner,
            })
            .await
            .unwrap();
    }
    runtime
        .submit(generate_command(
            CommandId::new(),
            fixture.worker_run,
            AttemptId::new(),
            fixture.worker_task,
            Scope::new(fixture.project, None, None).unwrap(),
            fixture.worker,
            MessageId::new(),
            "Return ok.",
            Some(32),
        ))
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    fixture
}

async fn complete_task_with_large_tool_result(
    root: &std::path::Path,
    project: ProjectId,
    worker: SeatId,
    task: TaskId,
    answer: String,
) -> RunId {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root,
        Arc::new(GatedAnswerProvider {
            started: started.clone(),
            release: release.clone(),
            answer,
        }),
    );
    let run = RunId::new();
    let attempt = AttemptId::new();
    let worker_runtime = runtime.clone();
    let worker_turn = tokio::spawn(async move {
        worker_runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                worker,
                MessageId::new(),
                "Run the shell command and report its result.",
                Some(32),
            ))
            .await
    });
    started.notified().await;

    let call_id = ToolCallId::new();
    let shell_call = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(
            ToolCall::new(
                call_id,
                "project.shell",
                serde_json::json!({"action": "run", "command": "printf large output"}),
            )
            .unwrap(),
        )],
    );
    runtime
        .persist_transcript(run, attempt, shell_call)
        .await
        .unwrap();
    let shell_output = "x".repeat(64 * 1024);
    let tool_result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            call_id,
            None,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!("stdout:\n{shell_output}\nstderr:\n"),
                }],
            },
        ))],
    );
    assert!(serde_json::to_vec(&tool_result).unwrap().len() > 64 * 1024);
    runtime
        .persist_transcript(run, attempt, tool_result)
        .await
        .unwrap();

    release.notify_one();
    worker_turn.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    run
}

fn result_call(task: TaskId) -> ToolCall {
    ToolCall::new(
        ToolCallId::new(),
        "project.read_task_result",
        serde_json::json!({"task_id": task.to_string()}),
    )
    .unwrap()
}

async fn read_task_result_json(
    runtime: &Runtime,
    project: ProjectId,
    lead: SeatId,
    lead_run: RunId,
    task: TaskId,
) -> serde_json::Value {
    let outcome = crate::team_composition::read_project_task_result(
        runtime,
        project,
        lead,
        lead_run,
        &result_call(task),
        CancellationToken::new(),
    )
    .await;
    let ToolOutcome::Success { content } = outcome else {
        panic!("the designated Lead should read the completed result: {outcome:?}");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("the task result should be one JSON text block");
    };
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn lead_can_read_result_after_large_tool_message_and_large_final_answer() {
    let root = tempfile::tempdir().unwrap();
    let fixture = prepare_fixture(root.path()).await;
    let short_result_run = complete_task_with_large_tool_result(
        root.path(),
        fixture.project,
        fixture.worker,
        fixture.worker_auth_task,
        "short complete answer".into(),
    )
    .await;
    let large_answer = "valid final answer ".repeat(5_000);
    let large_result_run = complete_task_with_large_tool_result(
        root.path(),
        fixture.project,
        fixture.worker,
        fixture.large_result_task,
        large_answer.clone(),
    )
    .await;

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(GatedToolProvider {
            started: started.clone(),
            release: release.clone(),
        }),
        team_tools(fixture.project),
    );
    let lead_runtime = runtime.clone();
    let lead = fixture.lead;
    let project = fixture.project;
    let lead_task = fixture.lead_task;
    let lead_run = RunId::new();
    let lead_turn = tokio::spawn(async move {
        lead_runtime
            .submit(generate_command(
                CommandId::new(),
                lead_run,
                AttemptId::new(),
                lead_task,
                Scope::new(project, None, None).unwrap(),
                lead,
                MessageId::new(),
                "Read the worker result.",
                Some(32),
            ))
            .await
    });
    started.notified().await;

    for (task, expected_run, expected_answer) in [
        (
            fixture.worker_auth_task,
            short_result_run,
            "short complete answer".to_owned(),
        ),
        (fixture.large_result_task, large_result_run, large_answer),
    ] {
        let result =
            read_task_result_json(&runtime, fixture.project, fixture.lead, lead_run, task).await;
        assert_eq!(result["run"], expected_run.to_string());
        assert_eq!(result["result"], expected_answer);
    }

    release.notify_one();
    lead_turn.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_lead_can_read_completed_task_result_and_missing_tasks_are_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let fixture = prepare_fixture(root.path()).await;
    let registration = ToolRegistration::project_read_task_result(fixture.project);
    assert_eq!(registration.schema().name, "project.read_task_result");
    assert_eq!(registration.project_scope(), Some(fixture.project));
    assert_eq!(
        registration.backend.requires_project_lead(),
        Some(fixture.project)
    );
    assert!(crate::tool_schema::supported_host_tool_schema(
        &registration.schema().schema
    ));
    assert!(crate::tool_schema::tool_arguments_match(
        &registration.schema().schema,
        &serde_json::json!({"task_id": fixture.worker_task.to_string()})
    ));

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(GatedToolProvider {
            started: started.clone(),
            release: release.clone(),
        }),
        team_tools(fixture.project),
    );
    let lead_runtime = runtime.clone();
    let lead = fixture.lead;
    let project = fixture.project;
    let lead_task = fixture.lead_task;
    let lead_run = RunId::new();
    let lead_turn = tokio::spawn(async move {
        lead_runtime
            .submit(generate_command(
                CommandId::new(),
                lead_run,
                AttemptId::new(),
                lead_task,
                Scope::new(project, None, None).unwrap(),
                lead,
                MessageId::new(),
                "Read the worker result.",
                Some(32),
            ))
            .await
    });
    started.notified().await;

    let result = read_task_result_json(
        &runtime,
        fixture.project,
        fixture.lead,
        lead_run,
        fixture.worker_task,
    )
    .await;
    assert_eq!(result["project"], fixture.project.to_string());
    assert_eq!(result["task"], fixture.worker_task.to_string());
    assert_eq!(result["run"], fixture.worker_run.to_string());
    assert_eq!(result["owner"], fixture.worker.to_string());
    assert_eq!(result["run_state"], "completed");
    assert_eq!(result["result"], "durable answer");

    let missing = crate::team_composition::read_project_task_result(
        &runtime,
        fixture.project,
        fixture.lead,
        lead_run,
        &result_call(TaskId::new()),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        missing,
        ToolOutcome::Error { code, .. } if code == "task_result_unavailable"
    ));

    release.notify_one();
    lead_turn.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn active_worker_cannot_read_a_project_task_result() {
    let root = tempfile::tempdir().unwrap();
    let fixture = prepare_fixture(root.path()).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(GatedToolProvider {
            started: started.clone(),
            release: release.clone(),
        }),
        team_tools(fixture.project),
    );
    let worker_runtime = runtime.clone();
    let worker = fixture.worker;
    let project = fixture.project;
    let task = fixture.worker_auth_task;
    let worker_run = RunId::new();
    let worker_turn = tokio::spawn(async move {
        worker_runtime
            .submit(generate_command(
                CommandId::new(),
                worker_run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                worker,
                MessageId::new(),
                "Check my access.",
                Some(32),
            ))
            .await
    });
    started.notified().await;

    let denied = crate::team_composition::read_project_task_result(
        &runtime,
        fixture.project,
        fixture.worker,
        worker_run,
        &result_call(fixture.worker_task),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        denied,
        ToolOutcome::Error { code, .. } if code == "not_authorized_as_lead"
    ));

    release.notify_one();
    worker_turn.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
