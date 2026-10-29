use super::*;
use hull_core::CommandId;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn create_prompt_task_with_input(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    messages: Vec<Message>,
) {
    let input = runtime
        .write_task_execution_input_artifact(project, task, messages)
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "bounded instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
            input,
        })
        .await
        .unwrap();
}

async fn create_prompt_project(
    runtime: &Runtime,
    root: Option<std::path::PathBuf>,
) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Prompt fixture".into(),
            root,
        })
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    (project, seat)
}

#[tokio::test]
async fn prompt_context_finds_seats_beyond_roster_limit_without_cross_project_access() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = test_runtime(directory.path());
    let (project, _) = create_prompt_project(&runtime, Some(directory.path().to_path_buf())).await;
    for _ in 0..500 {
        create_test_seat(&runtime, project, SeatId::new()).await;
    }
    let target = SeatId::new();
    create_test_seat(&runtime, project, target).await;
    let roster = runtime.project_roster(project, 500).await.unwrap();
    assert!(roster.has_more);
    assert!(!roster.seats.iter().any(|seat| seat.id == target));
    let projection = runtime
        .prompt_context(project, target, PromptContextOptions::default())
        .await
        .unwrap();
    assert_eq!(projection.seat_role_metadata, "worker");

    let (other_project, _) =
        create_prompt_project(&runtime, Some(directory.path().to_path_buf())).await;
    let denied = runtime
        .prompt_context(other_project, target, PromptContextOptions::default())
        .await;
    assert!(matches!(
        denied,
        Err(RuntimeError::PromptContextSeatUnavailable)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn prompt_context_projects_effective_global_and_project_layers_without_provider_calls() {
    let runtime_root = tempfile::tempdir().unwrap();
    let project_root = runtime_root.path().join("project");
    let data_dir = runtime_root.path().join("hull-data");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::write(data_dir.join("AGENTS.md"), "global instructions")
        .await
        .unwrap();
    tokio::fs::write(project_root.join("AGENTS.md"), "project instructions")
        .await
        .unwrap();
    tokio::fs::write(project_root.join("CLAUDE.md"), "ignored instructions")
        .await
        .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_hooks(
        runtime_root.path(),
        &project_root,
        &data_dir,
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    )
    .await;
    let (project, seat) = create_prompt_project(&runtime, Some(project_root)).await;

    let snapshot = runtime
        .prompt_context(project, seat, PromptContextOptions::default())
        .await
        .unwrap();
    assert_eq!(snapshot.seat_role_metadata, "worker");
    assert_eq!(
        snapshot
            .layers
            .iter()
            .map(|layer| layer.kind)
            .collect::<Vec<_>>(),
        [
            PromptLayerKind::Base,
            PromptLayerKind::GlobalInstructions,
            PromptLayerKind::ProjectInstructions,
            PromptLayerKind::Environment,
        ]
    );
    assert_eq!(snapshot.layers[1].content, "global instructions");
    assert_eq!(snapshot.layers[2].content, "project instructions");
    assert!(snapshot.combined_prompt.contains("Date: "));
    assert!(
        snapshot
            .diagnostics
            .iter()
            .any(|message| message.contains("CLAUDE.md is ignored"))
    );
    assert!(
        snapshot
            .diagnostics
            .iter()
            .any(|message| message.contains("role remains metadata only"))
    );
    assert!(snapshot.layers.iter().all(|layer| matches!(
        layer.token_measurement,
        TokenMeasurement::Unavailable { .. }
    )));
    assert!(
        snapshot
            .diagnostics
            .iter()
            .any(|message| message.contains("preview only"))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let preview = runtime
        .prompt_context(
            project,
            seat,
            PromptContextOptions {
                system_prompt: Some("replacement base".into()),
                append_system_prompt: Some("extra guidance".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        preview.layers[0].content,
        "replacement base\n\nextra guidance"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let missing_seat = runtime
        .prompt_context(project, SeatId::new(), PromptContextOptions::default())
        .await;
    assert!(matches!(
        missing_seat,
        Err(RuntimeError::PromptContextSeatUnavailable)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn generation_sends_project_instruction_layers_after_the_base_prompt() {
    let runtime_root = tempfile::tempdir().unwrap();
    let project_root = runtime_root.path().join("project");
    let data_dir = runtime_root.path().join("hull-data");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::write(data_dir.join("AGENTS.md"), "global prompt layer")
        .await
        .unwrap();
    tokio::fs::write(project_root.join("AGENTS.md"), "project prompt layer")
        .await
        .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        runtime_root.path(),
        &project_root,
        &data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let (project, seat) = create_prompt_project(&runtime, Some(project_root)).await;
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Prompt composition".into(),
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
            "inspect prompt composition",
            Some(16),
        ))
        .await
        .unwrap();

    {
        let requests = requests.lock().unwrap();
        let system_text = requests[0]
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(system_text[0], super::super::DEFAULT_SEAT_SYSTEM_PROMPT);
        let global_position = system_text
            .iter()
            .position(|text| *text == "global prompt layer")
            .unwrap();
        let project_position = system_text
            .iter()
            .position(|text| *text == "project prompt layer")
            .unwrap();
        let environment_position = system_text
            .iter()
            .position(|text| text.starts_with("Date: "))
            .unwrap();
        assert!(global_position < project_position);
        assert!(project_position < environment_position);
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn rootless_project_prompt_keeps_environment_layer_without_project_instructions() {
    let runtime_root = tempfile::tempdir().unwrap();
    let project_root = runtime_root.path().join("project");
    let data_dir = runtime_root.path().join("hull-data");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::write(data_dir.join("AGENTS.md"), "global without project root")
        .await
        .unwrap();
    tokio::fs::write(
        project_root.join("AGENTS.md"),
        "unregistered project instructions",
    )
    .await
    .unwrap();
    let runtime = test_runtime_with_hooks(
        runtime_root.path(),
        &project_root,
        &data_dir,
        Arc::new(ScriptedProvider { calls: None }),
    )
    .await;
    let (project, seat) = create_prompt_project(&runtime, None).await;

    let messages = runtime
        .prompt_instruction_messages(project, seat, false)
        .await
        .unwrap();
    let system_text = messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(system_text.contains(&"global without project root"));
    assert!(
        system_text
            .iter()
            .any(|text| { text.contains("CWD: unavailable (project has no registered root)") })
    );
    assert!(!system_text.contains(&"unregistered project instructions"));
    let preview = runtime
        .prompt_context(project, seat, PromptContextOptions::default())
        .await
        .unwrap();
    assert!(
        preview
            .combined_prompt
            .contains("global without project root")
    );
    assert!(
        preview
            .combined_prompt
            .contains("CWD: unavailable (project has no registered root)")
    );
    assert!(
        !preview
            .layers
            .iter()
            .any(|layer| layer.kind == PromptLayerKind::ProjectInstructions)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn cli_parses_seat_context_inspection_options() {
    let request = cli::parse_args(&[
        "seat".into(),
        "seat-id".into(),
        "context".into(),
        "--system-prompt".into(),
        "replacement".into(),
        "--append-system-prompt".into(),
        "extra".into(),
    ])
    .unwrap();
    assert_eq!(
        request.command,
        cli::CliCommand::SeatContext {
            seat: "seat-id".into(),
            system_prompt: Some("replacement".into()),
            append_system_prompt: Some("extra".into()),
        }
    );
}

#[tokio::test]
async fn generation_rejects_truncated_instructions_without_dispatch_or_input_loss() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let data_dir = root.path().join("data");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::write(
        data_dir.join("AGENTS.md"),
        "x".repeat(crate::prompt_context::MAX_INSTRUCTION_BYTES + 1),
    )
    .await
    .unwrap();
    tokio::fs::write(
        project_root.join("AGENTS.md"),
        "must not silently disappear",
    )
    .await
    .unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
    let (project, seat) = create_prompt_project(&runtime, Some(project_root.clone())).await;
    let task = TaskId::new();
    let authored = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Preserve this exact request.\nIncluding the second line.".into(),
        }],
    )];
    create_prompt_task_with_input(&runtime, project, seat, task, authored.clone()).await;
    let preview = runtime
        .prompt_context(project, seat, PromptContextOptions::default())
        .await
        .unwrap();
    assert_eq!(
        preview
            .layers
            .iter()
            .filter(|layer| layer.truncated)
            .count(),
        2
    );
    let error = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Preserve this exact request.\nIncluding the second line.",
            Some(16),
        ))
        .await
        .unwrap_err();
    let RuntimeError::PromptInstructionsTruncated(diagnostic) = error else {
        panic!("expected actionable truncation error, got {error:?}");
    };
    assert!(diagnostic.contains(&data_dir.join("AGENTS.md").display().to_string()));
    assert!(diagnostic.contains(&project_root.join("AGENTS.md").display().to_string()));
    assert!(requests.lock().unwrap().is_empty());
    assert_eq!(
        runtime
            .task_execution_input(project, task)
            .await
            .unwrap()
            .messages,
        authored
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = test_runtime(root.path());
    assert_eq!(
        reopened
            .task_execution_input(project, task)
            .await
            .unwrap()
            .messages,
        authored
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
