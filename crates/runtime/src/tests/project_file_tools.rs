use super::*;
use hull_core::{DeliveryPolicy, SeatModelRoute, SeatModelTarget};

fn assert_large_patch_file(path: &std::path::Path, content_len: usize) {
    let contents = fs::read(path).unwrap();
    assert_eq!(contents.len(), content_len + 1);
    assert!(contents[..content_len].iter().all(|byte| *byte == b'x'));
    assert_eq!(contents.get(content_len), Some(&b'\n'));
}

fn assert_file_contents(path: &std::path::Path, expected: &str) {
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

fn assert_undo_paths(undo: &crate::ProjectUndoResult, expected: &[&str]) {
    assert_eq!(
        undo.restored_paths.len(),
        expected.len(),
        "undo result: {undo:?}"
    );
    for path in expected {
        assert!(
            undo.restored_paths
                .contains(&ProjectRelativePath::new(*path).unwrap())
        );
    }
}

struct UndoAvailabilityProvider {
    calls: Arc<AtomicUsize>,
    observed_outcome: Arc<Mutex<Option<ToolOutcome>>>,
    tool_name: &'static str,
    arguments: serde_json::Value,
}

impl hull_providers::Provider for UndoAvailabilityProvider {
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
        if invocation > 0 {
            let observed_outcome = self.observed_outcome.clone();
            let outcome = request
                .messages()
                .iter()
                .flat_map(hull_core::Message::content)
                .find_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                    _ => None,
                });
            return Box::pin(async move {
                *observed_outcome.lock().unwrap() = outcome;
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }

        let provider_call_id = ProviderCallId::new("oversized-before-image").unwrap();
        let Some(name) = request
            .tools()
            .iter()
            .find(|tool| tool.name == self.tool_name)
            .map(|tool| tool.name.clone())
        else {
            return Box::pin(async { Err(ProviderError::Transient) });
        };
        let arguments = self.arguments.clone();
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index: 0,
                    fragment: serde_json::to_string(&arguments).unwrap(),
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name,
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This test exercises the public tool write and the exact result returned to the model."
)]
async fn successful_write_of_large_file_has_no_undo_unavailable_warning() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(project_root.join("notes")).unwrap();
    fs::write(
        project_root.join("notes/output.txt"),
        vec![b'x'; 8 * 1024 * 1024 + 1],
    )
    .unwrap();
    let observed_outcome = Arc::new(Mutex::new(None));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(UndoAvailabilityProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            observed_outcome: observed_outcome.clone(),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "notes/output.txt",
                "content": "replacement",
                "expected_hash": null
            }),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "replace notes/output.txt",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(project_root.join("notes/output.txt")).unwrap(),
        "replacement"
    );
    let observed_outcome = observed_outcome.lock().unwrap().clone().unwrap();
    let ToolOutcome::Success { content } = observed_outcome else {
        panic!("successful file installation should return a success result");
    };
    assert!(content.iter().any(|block| {
        matches!(block, ContentBlock::Text { text }
            if text.starts_with("installed notes/output.txt ")
                && !text.contains("undo is unavailable"))
    }));
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This test exercises the public write result when Store cannot retain a complete before-image."
)]
async fn over_budget_project_write_reports_undo_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::File::create(project_root.join("large.txt"))
        .unwrap()
        .set_len(256_u64 * 1024 * 1024 + 1)
        .unwrap();
    let observed_outcome = Arc::new(Mutex::new(None));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(UndoAvailabilityProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            observed_outcome: observed_outcome.clone(),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "large.txt",
                "content": "replacement",
                "expected_hash": null
            }),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "replace large.txt",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read(project_root.join("large.txt")).unwrap(),
        b"replacement"
    );
    let observed_outcome = observed_outcome.lock().unwrap().clone().unwrap();
    let ToolOutcome::Success { content } = observed_outcome else {
        panic!("the large-file replacement should succeed");
    };
    assert!(content.iter().any(|block| {
        matches!(block, ContentBlock::Text { text }
            if text.starts_with("installed large.txt ")
                && text.contains("undo is unavailable for this tool round because a complete before-image was not retained"))
    }));
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This CLI regression covers fresh-store routing, queue-less execution, and the installed file in one real path."
)]
async fn plain_seat_send_can_write_a_project_file_on_a_fresh_store() {
    let scratch = tempfile::tempdir().unwrap();
    let data_dir = scratch.path().join("data");
    let project_root = scratch.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        &data_dir,
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: Arc::new(AtomicBool::new(false)),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "notes.txt",
                "content": "alpha",
                "expected_hash": null
            }),
            fragment: r#"{"path":"notes.txt","content":"alpha","expected_hash":null}"#.into(),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fresh store write".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                0,
                DeliveryPolicy::Automatic,
            )
        })
        .await
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("routes/provider-routes.json").unwrap(),
        ContentHash::sha256(b"fresh store plain send write"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source).unwrap()),
        )
        .await
        .unwrap();

    let response = crate::cli::execute(
        &runtime,
        project,
        &data_dir.join("artifacts"),
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "Write notes.txt containing alpha".into(),
            route: None,
            source: None,
            effort: Some(ProviderEffort::Low),
            max_output_tokens: Some(128),
        },
    )
    .await
    .unwrap();
    let task: TaskId = serde_json::from_value(response["task"].clone()).unwrap();
    let snapshot = runtime.snapshot(project).await.unwrap();
    let task_record = snapshot
        .tasks
        .iter()
        .find(|record| record.id == task)
        .unwrap();
    assert!(
        task_record.queue_items.is_empty(),
        "SeatSend remains queue-less"
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(
        events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: hull_core::ToolOutcome::Success { .. },
                ..
            }
        )),
        "the queue-less write is returned as a successful tool result"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "alpha"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_project_write_accepts_content_above_previous_one_mib_limit() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let content = "x".repeat(1024 * 1024 + 1);
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(UndoAvailabilityProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            observed_outcome: Arc::new(Mutex::new(None)),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "large.txt",
                "content": content,
                "expected_hash": null
            }),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "write a large file",
            Some(64),
        ))
        .await
        .unwrap();

    let written = fs::read(project_root.join("large.txt")).unwrap();
    assert_eq!(written.len(), 1024 * 1024 + 1);
    assert!(written.iter().all(|byte| *byte == b'x'));
}

async fn seed_project_mutation_conflict_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
) -> (RunContext, ProjectId) {
    let context = runtime
        .store_call(move |store| {
            store.create_project(CommandId::new(), project, "Mutation conflict")?;
            store.create_seat(CommandId::new(), project, seat, "Builder", "builder")?;
            store.create_task(
                CommandId::new(),
                project,
                task,
                "Guard a write",
                QueueItemId::new(),
                seat,
            )?;
            let context = RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"fixture route"),
                )],
            );
            store.begin_run(context.clone())?;
            let source_revision = SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"fixture route"),
            );
            store.start_attempt(
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "test-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                None,
            )?;
            Ok(context)
        })
        .await
        .unwrap();
    (context, project)
}

#[tokio::test]
async fn stale_project_write_hash_does_not_install_or_leave_a_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), b"current").unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let (context, project_id) =
        seed_project_mutation_conflict_run(&runtime, project, seat, task, run, attempt).await;

    let result = runtime
        .write_project_file_for_turn(
            project,
            project_root,
            &super::project_mutation::ProjectMutationContext::new(context.clone(), 1, project_id)
                .unwrap(),
            ProjectRelativePath::new("notes.txt").unwrap(),
            Some(ContentHash::sha256(b"stale")),
            b"replacement".to_vec(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(result.is_none());
    assert_eq!(
        fs::read(root.path().join("project/notes.txt")).unwrap(),
        b"current"
    );

    let snapshots = runtime
        .store_call(move |store| store.project_mutation_snapshots(project, run, seat, 1))
        .await
        .unwrap();
    assert_eq!(snapshots, Vec::new());
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                context.owner,
            )?;
            store.transition_run(CommandId::new(), run, RunState::Completed, context.owner)?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn project_edit_accepts_a_read_from_the_same_run_in_the_previous_tool_round() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_undo_unavailable = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            saw_undo_unavailable: saw_undo_unavailable.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: saw_changed_file_error.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Replace before with after",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(!saw_undo_unavailable.load(Ordering::SeqCst));
    assert!(!saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "after"
    );
}

#[tokio::test]
async fn project_edit_streams_a_large_file_across_a_scan_chunk_boundary() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let marker_start = 32 * 1024 - 3;
    let mut original = vec![b'x'; 2 * 1024 * 1024];
    original[marker_start..marker_start + b"before".len()].copy_from_slice(b"before");
    fs::write(project_root.join("notes.txt"), &original).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_undo_unavailable = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            saw_undo_unavailable: saw_undo_unavailable.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: saw_changed_file_error.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Replace before with after",
            Some(32),
        ))
        .await
        .unwrap();

    let mut expected = original;
    expected[marker_start..marker_start + b"after".len()].copy_from_slice(b"after");
    expected.drain(marker_start + b"after".len()..marker_start + b"before".len());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(!saw_changed_file_error.load(Ordering::SeqCst));
    assert!(!saw_undo_unavailable.load(Ordering::SeqCst));
    assert_eq!(fs::read(project_root.join("notes.txt")).unwrap(), expected);
}

#[tokio::test]
async fn project_edit_rejects_a_file_changed_after_the_authorized_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let file_path = project_root.join("notes.txt");
    let marker_start = 32 * 1024 - 3;
    let mut original = vec![b'x'; 2 * 1024 * 1024];
    original[marker_start..marker_start + b"before".len()].copy_from_slice(b"before");
    fs::write(&file_path, original).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_undo_unavailable = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            saw_undo_unavailable,
            change_file_before_edit: Some(file_path.clone()),
            saw_changed_file_error: saw_changed_file_error.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Edit the file only if it has not changed",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(file_path).unwrap(), "external change");
}

#[tokio::test]
async fn public_project_read_returns_bounded_project_content_to_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(project_root.join("docs")).unwrap();
    fs::write(project_root.join("docs/readme.txt"), "project content").unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            tool_name: "project.read_file",
            arguments: serde_json::json!({"path": "docs/readme.txt"}),
            fragment: r#"{"path":"docs/readme.txt"}"#.into(),
        }),
        vec![ToolRegistration::project_file_read(project, project_root)],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "read docs/readme.txt",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
}

#[tokio::test]
async fn public_project_apply_patch_dispatch_installs_validated_files_and_undo_restores_them() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("updated.txt"), "before\n").unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let large_line = "x".repeat(2 * 1024 * 1024);
    let patch = format!(
        "*** Begin Patch\n*** Add File: created.txt\n+from patch\n*** Add File: second.txt\n+second patch\n*** Add File: large.txt\n+{large_line}\n*** Update File: updated.txt\n@@\n-before\n+after\n*** End Patch"
    );
    let arguments = serde_json::json!({"patch": patch});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            tool_name: "project.apply_patch",
            fragment: serde_json::to_string(&arguments).unwrap(),
            arguments,
        }),
        vec![ToolRegistration::project_apply_patch(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "generate".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "create the file with a patch",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(project_root.join("created.txt")).unwrap(),
        "from patch\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("second.txt")).unwrap(),
        "second patch\n"
    );
    assert_large_patch_file(&project_root.join("large.txt"), large_line.len());
    assert_file_contents(&project_root.join("updated.txt"), "after\n");
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    let undo = crate::cli::execute(
        &runtime,
        project,
        &project_root,
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "/undo".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        },
    )
    .await
    .unwrap();
    let undo: crate::ProjectUndoResult = serde_json::from_value(undo).unwrap();
    assert_undo_paths(
        &undo,
        &["created.txt", "second.txt", "large.txt", "updated.txt"],
    );
    assert_eq!(undo.seat, seat);
    assert!(!project_root.join("created.txt").exists());
    assert!(!project_root.join("second.txt").exists());
    assert!(!project_root.join("large.txt").exists());
    assert_file_contents(&project_root.join("updated.txt"), "before\n");
}

#[tokio::test]
async fn public_project_apply_patch_installs_changes_to_multiple_oversized_targets() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let oversized = [b"before\n".as_slice(), &vec![b'x'; 8 * 1024 * 1024 + 1]].concat();
    fs::write(project_root.join("oversized.txt"), &oversized).unwrap();
    fs::write(project_root.join("second-oversized.txt"), &oversized).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let observed_outcome = Arc::new(Mutex::new(None));
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Update File: oversized.txt\n@@\n-before\n+after\n*** Update File: second-oversized.txt\n@@\n-before\n+after\n*** End Patch";
    let arguments = serde_json::json!({"patch": patch});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(UndoAvailabilityProvider {
            calls: provider_calls.clone(),
            observed_outcome: observed_outcome.clone(),
            tool_name: "project.apply_patch",
            arguments,
        }),
        vec![ToolRegistration::project_apply_patch(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "apply the patch",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    let observed_outcome = observed_outcome.lock().unwrap().clone().unwrap();
    let ToolOutcome::Success { content } = observed_outcome else {
        panic!("oversized patch should install and return a success result");
    };
    assert!(content.iter().any(|block| {
        matches!(block, ContentBlock::Text { text }
            if text == "Applied patch to 2 project files.")
    }));
    let updated = fs::read(project_root.join("oversized.txt")).unwrap();
    assert_eq!(&updated[..6], b"after\n");
    assert_eq!(updated.len(), 6 + 8 * 1024 * 1024 + 1);
    assert!(updated[6..].iter().all(|byte| *byte == b'x'));
    let second_updated = fs::read(project_root.join("second-oversized.txt")).unwrap();
    assert_eq!(&second_updated[..6], b"after\n");
    assert_eq!(second_updated.len(), 6 + 8 * 1024 * 1024 + 1);
    assert!(second_updated[6..].iter().all(|byte| *byte == b'x'));
}
