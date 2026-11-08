use super::*;

struct InstructionsPathProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    saw_path_schema: Arc<AtomicBool>,
    saw_purpose_prompt: Arc<AtomicBool>,
    saw_invalid_command: Arc<AtomicBool>,
    instructions_path: String,
}

struct PurposeObservingProvider {
    saw_purpose: Arc<AtomicBool>,
}

impl Provider for PurposeObservingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let saw_purpose = self.saw_purpose.clone();
        Box::pin(async move {
            saw_purpose.store(
                request.messages().iter().any(|message| {
                    message.role() == Role::System
                        && message.content().iter().any(|block| {
                            matches!(block, ContentBlock::Text { text }
                                if text.contains("Reusable seat purpose:\nKeep the seat focused on reliable Rust releases.")
                                    && !text.contains("Review Rust diffs, reproduce concrete failures, and report evidence."))
                        })
                }),
                Ordering::SeqCst,
            );
            Ok(text_response())
        })
    }
}

impl Provider for InstructionsPathProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let saw_tool_result = self.saw_tool_result.clone();
        let saw_path_schema = self.saw_path_schema.clone();
        let saw_purpose_prompt = self.saw_purpose_prompt.clone();
        let saw_invalid_command = self.saw_invalid_command.clone();
        let path = self.instructions_path.clone();
        Box::pin(async move {
            saw_path_schema.store(
                request.tools().iter().any(|tool| {
                    tool.name == "project.create_seat"
                        && tool.schema["properties"]["instructions_path"].is_object()
                        && tool.schema["properties"]["purpose"].is_object()
                }),
                Ordering::SeqCst,
            );
            if request.messages().iter().any(|message| {
                message.role() == Role::System
                    && message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text }
                            if text.contains("Reusable seat purpose:\nReview Rust diffs, reproduce concrete failures, and report evidence."))
                    })
            }) {
                saw_purpose_prompt.store(true, Ordering::SeqCst);
            }
            if invocation > 0 {
                let saw_result = request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Success { .. } | ToolOutcome::Error { .. }))
                    })
                });
                let saw_error = request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_seat_command"))
                    })
                });
                saw_tool_result.store(saw_result, Ordering::SeqCst);
                saw_invalid_command.store(saw_error, Ordering::SeqCst);
                return Ok(text_response());
            }
            let name = "project.create_seat";
            let arguments = serde_json::json!({
                "name": "Path worker",
                "instructions_path": path,
                "purpose": "Review Rust diffs, reproduce concrete failures, and report evidence."
            });
            let provider_call_id = ProviderCallId::new("instructions-path-call")
                .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: name.into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

async fn run_create_seat_with_instructions_path(
    instructions_path: &str,
    fixture_path: &str,
    fixture_content: &str,
) -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<Mutex<Option<Runtime>>>,
) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    std::fs::create_dir_all(&project_root).unwrap();
    let fixture = project_root.join(fixture_path);
    std::fs::create_dir_all(fixture.parent().unwrap()).unwrap();
    std::fs::write(fixture, fixture_content).unwrap();

    let project = ProjectId::new();
    let task = TaskId::new();
    let observed_runtime = Arc::new(Mutex::new(None));
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let saw_path_schema = Arc::new(AtomicBool::new(false));
    let saw_purpose_prompt = Arc::new(AtomicBool::new(false));
    let saw_invalid_command = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(InstructionsPathProvider {
        calls: provider_calls,
        saw_tool_result: saw_tool_result.clone(),
        saw_path_schema: saw_path_schema.clone(),
        saw_purpose_prompt: saw_purpose_prompt.clone(),
        saw_invalid_command: saw_invalid_command.clone(),
        instructions_path: instructions_path.to_owned(),
    });
    let runtime = test_runtime_with_tools(root.path(), provider, team_tools(project));
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Create seat from project instructions".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Create a worker from its instruction file".into(),
            queue_item: QueueItemId::new(),
            owner: lead,
        })
        .await
        .unwrap();
    *observed_runtime.lock().unwrap() = Some(runtime.clone());
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            lead,
            MessageId::new(),
            "Create a worker using the project instruction file.",
            Some(64),
        ))
        .await
        .unwrap();

    (
        root,
        runtime,
        project,
        saw_tool_result,
        saw_path_schema,
        saw_purpose_prompt,
        saw_invalid_command,
        observed_runtime,
    )
}

#[tokio::test]
async fn create_seat_first_instructions_are_durable_and_dispatchable() {
    let instructions = "Review the active queue and summarize readiness.";
    let (
        root,
        runtime,
        project,
        saw_tool_result,
        saw_path_schema,
        saw_purpose_prompt,
        saw_invalid,
        observed,
    ) = run_create_seat_with_instructions_path(
        "instructions/worker.md",
        "instructions/worker.md",
        instructions,
    )
    .await;

    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert!(saw_path_schema.load(Ordering::SeqCst));
    assert!(!saw_invalid.load(Ordering::SeqCst));
    let roster = runtime.project_roster(project, 20).await.unwrap();
    let worker = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Path worker")
        .unwrap();
    let snapshot = runtime.snapshot(project).await.unwrap();
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.title == "Initial seat instructions")
        .unwrap();
    assert_eq!(task.queue_items.first().unwrap().owner, worker.id);
    let input = runtime
        .task_execution_input(project, task.id)
        .await
        .unwrap();
    assert!(input.messages.iter().any(|message| {
        message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::Text { text } if text == instructions))
    }));
    assert!(!input.messages.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.contains("Review Rust diffs, reproduce concrete failures, and report evidence."))
        })
    }));

    let now = runtime.scheduler_now().unwrap();
    let mut due_wakes = runtime.pending_wakes_due(project, now, 20).await.unwrap();
    assert_eq!(
        due_wakes.len(),
        1,
        "created seat has one due first-work wake"
    );
    let wake = due_wakes.remove(0);
    let wake_id = wake.id;
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake,
            generate_command_id: CommandId::new(),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/test.toml").unwrap(),
                ContentHash::sha256(b"test route"),
            )),
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    let WakeDispatchOutcome::Dispatched {
        wake: dispatched_wake,
    } = outcome
    else {
        panic!("created seat's first-work wake was not dispatched: {outcome:?}");
    };
    assert_eq!(dispatched_wake, wake_id);
    assert!(
        saw_purpose_prompt.load(Ordering::SeqCst),
        "the new seat's first generation should receive its reusable purpose"
    );
    let startup = runtime.startup_snapshot(project, 20).await.unwrap();
    assert!(
        startup
            .runs
            .iter()
            .any(|run| { run.context.task == task.id && run.state == RunState::Completed })
    );

    *observed.lock().unwrap() = None;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_reopened_worker_reuses_purpose(root.path(), project, task.id, instructions).await;
}

async fn assert_reopened_worker_reuses_purpose(
    data_dir: &std::path::Path,
    project: ProjectId,
    original_task: TaskId,
    instructions: &str,
) {
    let saw_later_purpose = Arc::new(AtomicBool::new(false));
    let reopened = test_runtime_with_tools(
        data_dir,
        Arc::new(PurposeObservingProvider {
            saw_purpose: saw_later_purpose.clone(),
        }),
        team_tools(project),
    );
    let persisted = reopened
        .task_execution_input(project, original_task)
        .await
        .unwrap();
    assert!(persisted.messages.iter().any(|message| {
        message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::Text { text } if text == instructions))
    }));
    let reopened_roster = reopened.project_roster(project, 20).await.unwrap();
    let worker = reopened_roster
        .seats
        .iter()
        .find(|seat| seat.name == "Path worker")
        .unwrap();
    let worker_id = worker.id;
    let worker_name = worker.name.clone();
    reopened
        .store_call(move |store| {
            store.rename_seat(hull_store::RenameSeatInput {
                command_id: CommandId::new(),
                project,
                seat: worker_id,
                name: worker_name,
                purpose: Some("Keep the seat focused on reliable Rust releases.".into()),
                actor: Actor::User,
            })
        })
        .await
        .unwrap();
    let later_task = TaskId::new();
    reopened
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: later_task,
            title: "Independent follow-up after reopen".into(),
            queue_item: QueueItemId::new(),
            owner: worker.id,
        })
        .await
        .unwrap();
    reopened
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            later_task,
            Scope::new(project, None, None).unwrap(),
            worker.id,
            MessageId::new(),
            "Complete a separate follow-up task.",
            Some(64),
        ))
        .await
        .unwrap();
    assert!(saw_later_purpose.load(Ordering::SeqCst));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn create_seat_rejects_traversing_instructions_path() {
    let (root, runtime, project, saw_tool_result, saw_path_schema, _, saw_invalid, observed) =
        run_create_seat_with_instructions_path(
            "../outside.md",
            "../outside.md",
            "This content must not become seat instructions.",
        )
        .await;

    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert!(saw_path_schema.load(Ordering::SeqCst));
    assert!(saw_invalid.load(Ordering::SeqCst));
    let roster = runtime.project_roster(project, 20).await.unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert!(
        runtime
            .snapshot(project)
            .await
            .unwrap()
            .tasks
            .iter()
            .all(|task| task.title != "Initial seat instructions")
    );
    *observed.lock().unwrap() = None;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(root);
}
