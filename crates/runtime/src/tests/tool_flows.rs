use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path acceptance test asserts ordering across provider, broker, Store and transcript."
)]
async fn public_tool_proposal_is_committed_executed_and_returned_before_next_generation() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let schema = ToolSchema {
        name: "echo".into(),
        version: 1,
        schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
        schema: schema_value,
    };
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema,
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ToolLoopProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_tool_result.clone(),
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;
    let receipt = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();

    assert!(receipt.last_cursor.is_some());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(saw_tool_result.load(Ordering::SeqCst));

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let proposal_commit = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    sequence: 1,
                    ..
                } if event_run == run
            )
        })
        .unwrap();
    let effect_intent = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let effect_settled = events
        .iter()
        .position(|event| matches!(event.event, hull_core::DomainEvent::EffectSettled { .. }))
        .unwrap();
    let result_commit = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    sequence: 2,
                    ..
                } if event_run == run
            )
        })
        .unwrap();
    assert!(proposal_commit < effect_intent);
    assert!(effect_intent < effect_settled);
    assert!(effect_settled < result_commit);

    let records = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap();
    assert_eq!(records.len(), 4);
    let system_prompt: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[0].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(system_prompt.role(), Role::System);
    let proposal: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[1].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    let persisted_call = proposal
        .content()
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        persisted_call.provider_call_id().unwrap().as_str(),
        "provider-call-1"
    );
    let result: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[2].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    let persisted_result = result
        .content()
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result),
            _ => None,
        })
        .unwrap();
    assert_eq!(persisted_result.call_id(), persisted_call.id());
    assert_eq!(receipt.last_cursor, receipt.first_cursor);

    let replay = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let replay_after_reopen = reopened
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(replay_after_reopen, receipt);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn runtime_command_registry_expands_context_safely_and_reports_name_collisions() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_root = root.path().join("user");
    let commands_root = project_root.join(".agents/commands");
    let skills_root = project_root.join(".agents/skills");
    fs::create_dir_all(&commands_root).unwrap();
    fs::create_dir_all(skills_root.join("review-diff")).unwrap();
    fs::create_dir_all(user_root.join(".claude/commands")).unwrap();

    fs::write(
        skills_root.join("review-diff/SKILL.md"),
        "---\nname: review-diff\ndescription: Review project changes.\n---\nSkill shortcut body.",
    )
    .unwrap();
    fs::write(
        commands_root.join("review-diff.md"),
        "---\ndescription: Review a request with bounded project context.\n---\nReview $1 in $2. Request: $ARGUMENTS. Notes: @notes.md",
    )
    .unwrap();
    fs::write(
        user_root.join(".claude/commands/review-diff.md"),
        "Lower-priority user command.",
    )
    .unwrap();
    fs::write(
        commands_root.join("help.md"),
        "---\ndescription: Conflicts with a built-in.\n---\nNot a replacement for the built-in.",
    )
    .unwrap();
    fs::write(commands_root.join("unsafe-context.md"), "Read @external.md").unwrap();
    fs::write(commands_root.join("large-context.md"), "Read @large.md").unwrap();
    fs::write(project_root.join("notes.md"), "SAFE_CONTEXT_MARKER").unwrap();
    let outside_file = root.path().join("outside.md");
    fs::write(&outside_file, "OUTSIDE_CONTEXT_MARKER").unwrap();
    std::os::unix::fs::symlink(&outside_file, project_root.join("external.md")).unwrap();
    fs::write(
        project_root.join("large.md"),
        format!("{}LARGE_CONTEXT_MARKER", "x".repeat(64 * 1024)),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside_file, commands_root.join("linked-command.md")).unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Command acceptance".into(),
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
            title: "Exercise project command".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let registry = runtime
        .command_registry(project, Some(&user_root))
        .await
        .unwrap();
    let review = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "review-diff")
        .unwrap();
    assert_eq!(review.kind, CommandKind::Custom);
    assert_eq!(review.scope, Some(CommandScope::Project));
    assert_eq!(
        review
            .source
            .as_deref()
            .map(std::fs::canonicalize)
            .transpose()
            .unwrap(),
        Some(std::fs::canonicalize(commands_root.join("review-diff.md")).unwrap())
    );
    assert!(
        review
            .shadowed_sources
            .iter()
            .any(|source| { source.ends_with(".agents/skills/review-diff/SKILL.md") })
    );
    assert!(
        review
            .shadowed_sources
            .iter()
            .any(|source| { source.ends_with(".claude/commands/review-diff.md") })
    );
    let help = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "help")
        .unwrap();
    assert_eq!(help.kind, CommandKind::BuiltIn);
    assert!(
        help.shadowed_sources
            .iter()
            .any(|source| source.ends_with(".agents/commands/help.md"))
    );

    let original = "/review-diff \"login failure\" api additional context";
    let invocation = registry.parse(original).unwrap().unwrap();
    let expanded = registry.expand(&invocation, Some(&project_root)).unwrap();
    assert_eq!(expanded.original_message, original);
    assert!(
        expanded
            .instruction_layer
            .contains("Review login failure in api.")
    );
    assert!(
        expanded
            .instruction_layer
            .contains("Request: login failure api additional context.")
    );
    assert!(expanded.instruction_layer.contains("SAFE_CONTEXT_MARKER"));
    assert_eq!(
        registry.expand(
            &registry.parse("/unsafe-context").unwrap().unwrap(),
            Some(&project_root)
        ),
        Err(CommandError::ContextFile)
    );
    let large_context = registry
        .expand(
            &registry.parse("/large-context").unwrap().unwrap(),
            Some(&project_root),
        )
        .unwrap();
    assert!(
        large_context
            .instruction_layer
            .contains("LARGE_CONTEXT_MARKER")
    );
    assert_eq!(
        registry.expand(
            &registry.parse("/linked-command").unwrap().unwrap(),
            Some(&project_root)
        ),
        Err(CommandError::Changed)
    );

    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: expanded.instruction_layer,
            },
            ContentBlock::Text {
                text: expanded.original_message,
            },
        ],
    );
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![message],
            max_output_tokens: Some(64),
            effort: None,
        })
        .await
        .unwrap();

    let requests = requests.lock().unwrap();
    let user_message = requests[0]
        .iter()
        .find(|message| message.role() == Role::User)
        .unwrap();
    assert!(matches!(
        &user_message.content()[0],
        ContentBlock::Text { text }
            if text.contains("SAFE_CONTEXT_MARKER") && text.contains("<hull-command name=\"/review-diff\"")
    ));
    assert!(matches!(
        &user_message.content()[1],
        ContentBlock::Text { text } if text == original
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn imported_seat_instructions_reach_generation_with_pinned_source() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let instruction_path = ProjectRelativePath::new("roles/builder.md").unwrap();
    let instruction_text = "PORTABLE_BUILDER_INSTRUCTION_MARKER";
    std::fs::write(
        project_root.join(instruction_path.as_str()),
        instruction_text,
    )
    .unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Builder","role":"builder","instructions":"roles/builder.md"}}]}}"#
        ),
    )
    .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    );
    let imported = runtime
        .import_project_folder(project_root)
        .await
        .unwrap()
        .unwrap();
    assert!(imported.created);
    assert_eq!(imported.project, project);
    let repeated_import = runtime
        .import_project_folder(root.path().join("portable-project"))
        .await
        .unwrap()
        .unwrap();
    assert!(!repeated_import.created);
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Use portable role instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let run_id = RunId::new();
    let command_id = CommandId::new();
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let messages = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Start the task".into(),
        }],
    )];
    let make_generate = |command_id, run, attempt| RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope,
        owner: seat,
        route: RouteId::from("scripted-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        ),
        messages: messages.clone(),
        max_output_tokens: Some(64),
        effort: None,
    };
    let first_receipt = runtime
        .submit(make_generate(command_id, run_id, attempt))
        .await
        .unwrap();
    assert_eq!(requests.lock().unwrap().len(), 1);

    assert!(requests.lock().unwrap()[0].iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains(instruction_text))
            })
    }));
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let run_record = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run_id)
        .unwrap();
    assert!(run_record.context.sources.iter().any(|source| {
        source.path == instruction_path
            && source.content_hash == ContentHash::sha256(instruction_text.as_bytes())
    }));

    std::fs::write(
        root.path()
            .join("portable-project")
            .join(instruction_path.as_str()),
        "CHANGED_PORTABLE_BUILDER_INSTRUCTION",
    )
    .unwrap();
    let replayed_receipt = runtime
        .submit(make_generate(command_id, run_id, attempt))
        .await
        .unwrap();
    assert_eq!(replayed_receipt, first_receipt);

    assert!(matches!(
        runtime
            .submit(make_generate(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
            ))
            .await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
    assert_eq!(requests.lock().unwrap().len(), 1);

    assert!(matches!(
        runtime
            .import_project_folder(root.path().join("portable-project"))
            .await,
        Err(ProjectFolderImportError::Runtime(RuntimeError::Store(
            StoreError::ProjectDefinitionConflict
        )))
    ));
}

#[test]
fn host_tool_schema_keywords_are_rejected_at_registration() {
    let root = tempfile::tempdir().unwrap();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string", "pattern": "^[a-z]+$"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let registration = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: Arc::new(AtomicUsize::new(0)),
    }));
    let result = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        vec![registration],
    );
    assert!(matches!(result, Err(RuntimeError::InvalidToolRegistration)));
}
