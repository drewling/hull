use super::*;

async fn assert_project_operation_is_admitted(runtime: &Runtime, project: ProjectId) {
    let operation = runtime
        .store_call(move |store| store.begin_project_operation(project))
        .await
        .unwrap();
    runtime
        .store_call(move |store| operation.complete_without_generation(&store))
        .await
        .unwrap();
}

#[cfg(unix)]
fn assert_permission_mode(path: &std::path::Path, expected: u32) {
    use std::os::unix::fs::PermissionsExt;

    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o7777,
        expected
    );
}

struct UndoAvailabilityProvider {
    calls: Arc<AtomicUsize>,
    observed_outcome: Arc<Mutex<Option<ToolOutcome>>>,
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
            .find(|tool| tool.name == "project.write_file")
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
async fn successful_write_reports_when_undo_is_unavailable() {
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
            if text.contains("installed notes/output.txt")
                && text.contains("undo is unavailable")
                && text.contains("complete before-image was not retained"))
    }));
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path acceptance test checks staged filesystem writes and durable event ordering end to end."
)]
async fn public_project_write_uses_staged_store_protocol_and_returns_before_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "notes/output.txt",
                "content": "durable file",
                "expected_hash": null
            }),
            fragment:
                r#"{"path":"notes/output.txt","content":"durable file","expected_hash":null}"#
                    .into(),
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
            "write notes/output.txt",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(project_root.join("notes/output.txt")).unwrap(),
        "durable file"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let proposal = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 1, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let effect_intent = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let file_intent = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::FileWriteIntent { .. }
            )
        })
        .unwrap();
    let file_settled = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::FileWriteSettled {
                    status: hull_core::FileWriteStatus::Installed,
                    ..
                }
            )
        })
        .unwrap();
    let effect_settled = events
        .iter()
        .position(|envelope| matches!(envelope.event, hull_core::DomainEvent::EffectSettled { .. }))
        .unwrap();
    let result = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 2, .. }
                    if event_run == run
            )
        })
        .unwrap();
    assert!(proposal < effect_intent);
    assert!(effect_intent < file_intent);
    assert!(file_intent < file_settled);
    assert!(file_settled < effect_settled);
    assert!(effect_settled < result);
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
) -> (RunContext, crate::project_operation::ProjectOperationOwner) {
    let (context, permit) = runtime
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
            let operation = store.begin_project_operation(project)?;
            let fence = store
                .acquire_owner(
                    seat,
                    "project-mutation-conflict-test",
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                    &operation.as_ref(),
                )?
                .fence;
            let context = RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"fixture route"),
                )],
            );
            store.begin_run(CommandId::new(), context.clone(), &operation.as_ref())?;
            let source_revision = SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"fixture route"),
            );
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "test-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
                &operation.as_ref(),
            )?;
            operation.bind_generation(run, attempt)?;
            Ok((context, operation))
        })
        .await
        .unwrap();
    (
        context,
        crate::project_operation::ProjectOperationOwner::new(permit, project),
    )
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
    let (context, operation) =
        seed_project_mutation_conflict_run(&runtime, project, seat, task, run, attempt).await;
    let operation_ref = operation.reference();

    let result = runtime
        .write_project_file_for_turn(
            project,
            project_root,
            &super::project_mutation::ProjectMutationContext::new(
                context.clone(),
                1,
                operation_ref.clone(),
            )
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

    let fence = context.owner;
    let snapshots = runtime
        .store_call(move |store| store.project_mutation_snapshots(project, run, seat, 1, fence))
        .await
        .unwrap();
    assert_eq!(snapshots, Vec::new());
    runtime
        .store_call({
            let operation_ref = operation_ref.clone();
            let holder = "project-mutation-conflict-test".to_owned();
            move |store| {
                store.transition_attempt(
                    CommandId::new(),
                    run,
                    attempt,
                    AttemptState::Completed,
                    context.owner,
                    &operation_ref,
                )?;
                store.transition_run(
                    CommandId::new(),
                    run,
                    RunState::Completed,
                    context.owner,
                    &operation_ref,
                )?;
                store.release_owner(context.owner, &holder, &operation_ref)
            }
        })
        .await
        .unwrap();
    operation.complete_generation(&runtime).await.unwrap();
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
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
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
    assert!(!saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "after"
    );
}

#[tokio::test]
async fn project_edit_rejects_a_file_changed_after_the_authorized_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let file_path = project_root.join("notes.txt");
    fs::write(&file_path, "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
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
    let deleted_path = project_root.join("second.txt");
    fs::write(&deleted_path, "second patch\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&deleted_path, fs::Permissions::from_mode(0o751)).unwrap();
    }
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+from patch\n*** Delete File: second.txt\n*** End Patch";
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
    assert!(!deleted_path.exists());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    assert_eq!(
        runtime
            .latest_project_undo_file_count(project, seat)
            .await
            .unwrap(),
        Some(2)
    );

    assert_project_operation_is_admitted(&runtime, project).await;

    let undo = runtime
        .undo_latest_project_turn(project, seat, project_root.clone())
        .await
        .unwrap();
    assert_eq!(
        undo.restored_paths,
        vec![
            ProjectRelativePath::new("created.txt").unwrap(),
            ProjectRelativePath::new("second.txt").unwrap(),
        ],
        "undo result: {undo:?}"
    );
    assert!(!project_root.join("created.txt").exists());
    assert_eq!(fs::read_to_string(&deleted_path).unwrap(), "second patch\n");
    #[cfg(unix)]
    assert_permission_mode(&deleted_path, 0o751);
}

#[tokio::test]
async fn startup_patch_recovery_restores_a_partial_install_to_all_before_images() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("one.txt"), b"one after").unwrap();
    fs::write(root.join("two.txt"), b"two before").unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("one.txt").unwrap(),
                before: Some(b"one before".to_vec()),
                before_mode: None,
                before_hash: Some(ContentHash::sha256(b"one before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"one after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("two.txt").unwrap(),
                before: Some(b"two before".to_vec()),
                before_mode: None,
                before_hash: Some(ContentHash::sha256(b"two before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"two after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
        ],
    };

    let installed =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root.clone(), batch, None)
            .await
            .unwrap();

    assert!(
        !installed,
        "a partial install must be rolled back, not committed"
    );
    assert_eq!(fs::read(root.join("one.txt")).unwrap(), b"one before");
    assert_eq!(fs::read(root.join("two.txt")).unwrap(), b"two before");
}

#[cfg(unix)]
#[tokio::test]
async fn startup_patch_recovery_preserves_mode_changed_after_install() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let installed_path = root.join("one.sh");
    fs::write(&installed_path, b"one after").unwrap();
    fs::set_permissions(&installed_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(root.join("two.txt"), b"two before").unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("one.sh").unwrap(),
                before: Some(b"one before".to_vec()),
                before_mode: Some(0o644),
                before_hash: Some(ContentHash::sha256(b"one before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"one after")),
                after_mode: Some(0o644),
                newly_captured_snapshot: true,
            },
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("two.txt").unwrap(),
                before: Some(b"two before".to_vec()),
                before_mode: Some(0o644),
                before_hash: Some(ContentHash::sha256(b"two before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"two after")),
                after_mode: Some(0o644),
                newly_captured_snapshot: true,
            },
        ],
    };

    let installed =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root.clone(), batch, None)
            .await
            .unwrap();

    assert!(!installed, "the partial install must be rolled back");
    assert_eq!(fs::read(&installed_path).unwrap(), b"one before");
    assert_eq!(
        fs::metadata(installed_path).unwrap().permissions().mode() & 0o7777,
        0o600
    );
}

#[cfg(unix)]
#[tokio::test]
async fn startup_patch_recovery_refuses_to_delete_created_file_with_changed_mode() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let created = root.join("created.sh");
    fs::write(&created, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&created, fs::Permissions::from_mode(0o600)).unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![hull_store::PatchRecoveryMember {
            path: ProjectRelativePath::new("created.sh").unwrap(),
            before: None,
            before_mode: None,
            before_hash: None,
            after_exists: true,
            after_hash: Some(ContentHash::sha256(b"#!/bin/sh\n")),
            after_mode: Some(0o644),
            newly_captured_snapshot: true,
        }],
    };

    let result =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root, batch, None).await;

    assert!(result.is_err());
    assert_eq!(fs::read(&created).unwrap(), b"#!/bin/sh\n");
    assert_eq!(
        fs::metadata(created).unwrap().permissions().mode() & 0o7777,
        0o600
    );
}

#[cfg(unix)]
#[tokio::test]
async fn startup_patch_recovery_refuses_created_file_when_legacy_mode_is_unknown() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let created = root.join("created.sh");
    fs::write(&created, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&created, fs::Permissions::from_mode(0o600)).unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![hull_store::PatchRecoveryMember {
            path: ProjectRelativePath::new("created.sh").unwrap(),
            before: None,
            before_mode: None,
            before_hash: None,
            after_exists: true,
            after_hash: Some(ContentHash::sha256(b"#!/bin/sh\n")),
            after_mode: None,
            newly_captured_snapshot: true,
        }],
    };

    let result =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root, batch, None).await;

    assert!(result.is_err());
    assert_eq!(fs::read(&created).unwrap(), b"#!/bin/sh\n");
    assert_eq!(
        fs::metadata(created).unwrap().permissions().mode() & 0o7777,
        0o600
    );
}

#[tokio::test]
async fn startup_patch_recovery_does_not_touch_any_file_if_one_member_has_unexpected_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("one.txt"), b"one after").unwrap();
    fs::write(root.join("two.txt"), b"unexpected").unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("one.txt").unwrap(),
                before: Some(b"one before".to_vec()),
                before_mode: None,
                before_hash: Some(ContentHash::sha256(b"one before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"one after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("two.txt").unwrap(),
                before: Some(b"two before".to_vec()),
                before_mode: None,
                before_hash: Some(ContentHash::sha256(b"two before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"two after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
        ],
    };

    let result =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root.clone(), batch, None).await;

    assert!(
        result.is_err(),
        "unexpected bytes must keep recovery fail-closed"
    );
    assert_eq!(fs::read(root.join("one.txt")).unwrap(), b"one after");
    assert_eq!(fs::read(root.join("two.txt")).unwrap(), b"unexpected");
}

#[cfg(unix)]
#[tokio::test]
async fn startup_patch_recovery_restores_deleted_file_mode() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("other.txt"), b"other before").unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("deleted.sh").unwrap(),
                before: Some(b"#!/bin/sh\n".to_vec()),
                before_mode: Some(0o751),
                before_hash: Some(ContentHash::sha256(b"#!/bin/sh\n")),
                after_exists: false,
                after_hash: None,
                after_mode: None,
                newly_captured_snapshot: true,
            },
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("other.txt").unwrap(),
                before: Some(b"other before".to_vec()),
                before_mode: Some(0o644),
                before_hash: Some(ContentHash::sha256(b"other before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"other after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
        ],
    };

    let installed =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root.clone(), batch, None)
            .await
            .unwrap();

    assert!(!installed);
    let restored = root.join("deleted.sh");
    assert_eq!(fs::read(&restored).unwrap(), b"#!/bin/sh\n");
    assert_eq!(
        fs::metadata(restored).unwrap().permissions().mode() & 0o7777,
        0o751
    );
}

#[cfg(unix)]
#[tokio::test]
async fn startup_patch_recovery_leaves_deleted_file_missing_when_legacy_mode_is_unknown() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("other.txt"), b"other before").unwrap();
    let batch = hull_store::PatchRecoveryBatch {
        project: ProjectId::new(),
        run: RunId::new(),
        seat: SeatId::new(),
        tool_round: 1,
        root_identity: root.to_string_lossy().into_owned(),
        members: vec![
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("deleted.sh").unwrap(),
                before: Some(b"#!/bin/sh\n".to_vec()),
                before_mode: None,
                before_hash: Some(ContentHash::sha256(b"#!/bin/sh\n")),
                after_exists: false,
                after_hash: None,
                after_mode: None,
                newly_captured_snapshot: true,
            },
            hull_store::PatchRecoveryMember {
                path: ProjectRelativePath::new("other.txt").unwrap(),
                before: Some(b"other before".to_vec()),
                before_mode: Some(0o644),
                before_hash: Some(ContentHash::sha256(b"other before")),
                after_exists: true,
                after_hash: Some(ContentHash::sha256(b"other after")),
                after_mode: None,
                newly_captured_snapshot: true,
            },
        ],
    };

    let result =
        crate::project_apply_patch::reconcile_prepared_patch_batch(root.clone(), batch, None).await;

    assert!(result.is_err());
    assert!(!root.join("deleted.sh").exists());
    assert_eq!(fs::read(root.join("other.txt")).unwrap(), b"other before");
}
