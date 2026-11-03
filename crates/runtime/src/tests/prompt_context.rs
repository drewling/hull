use super::*;
use hull_core::{CommandId, ProjectRelativePath};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct WarningBoundaryProvider {
    capture: PromptCaptureProvider,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Provider for WarningBoundaryProvider {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability {
        self.capture.capabilities(route)
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            self.capture.stream(request, cancellation).await
        })
    }
}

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
            queue_item: Some(QueueItemId::new()),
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

async fn set_prompt_working_directory(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    path: ProjectRelativePath,
) {
    runtime
        .store_call(move |store| {
            let operation = store.begin_project_operation(project)?;
            let operation_ref = operation.as_ref();
            store.set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                0,
                Some(path),
                &operation_ref,
            )?;
            operation.complete_without_generation(&store)
        })
        .await
        .unwrap();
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

type CapturedProviderRequests = Arc<Mutex<Vec<Vec<Message>>>>;

struct ProjectInstructionFixture {
    _runtime_root: tempfile::TempDir,
    runtime: Runtime,
    requests: CapturedProviderRequests,
    canonical_working_directory: std::path::PathBuf,
    project: ProjectId,
    seat: SeatId,
}

async fn project_instruction_fixture() -> ProjectInstructionFixture {
    let runtime_root = tempfile::tempdir().unwrap();
    let project_root = runtime_root.path().join("project");
    let data_dir = runtime_root.path().join("hull-data");
    let working_directory = project_root.join("nested").join("work");
    let sibling_directory = project_root.join("nested").join("sibling");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::create_dir_all(&working_directory).await.unwrap();
    tokio::fs::create_dir_all(&sibling_directory).await.unwrap();
    let canonical_working_directory = tokio::fs::canonicalize(&working_directory).await.unwrap();
    tokio::fs::write(data_dir.join("AGENTS.md"), "global prompt layer")
        .await
        .unwrap();
    tokio::fs::write(project_root.join("AGENTS.md"), "project prompt layer")
        .await
        .unwrap();
    tokio::fs::write(working_directory.join("AGENTS.md"), "nested prompt layer")
        .await
        .unwrap();
    tokio::fs::write(sibling_directory.join("AGENTS.md"), "sibling prompt layer")
        .await
        .unwrap();

    let requests: CapturedProviderRequests = Arc::new(Mutex::new(Vec::new()));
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
    set_prompt_working_directory(
        &runtime,
        project,
        seat,
        ProjectRelativePath::new("nested/work").unwrap(),
    )
    .await;

    ProjectInstructionFixture {
        _runtime_root: runtime_root,
        runtime,
        requests,
        canonical_working_directory,
        project,
        seat,
    }
}

fn captured_system_text(requests: &CapturedProviderRequests) -> Vec<String> {
    let requests = requests.lock().unwrap();
    requests[0]
        .iter()
        .filter(|message| message.role() == Role::System)
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn assert_project_instruction_order(
    system_text: &[String],
    canonical_working_directory: &std::path::Path,
    revision_line: &str,
) {
    assert_eq!(system_text[0], super::super::DEFAULT_SEAT_SYSTEM_PROMPT);
    let position = |expected: &str| {
        system_text
            .iter()
            .position(|text| text == expected)
            .unwrap()
    };
    let global_position = position("global prompt layer");
    let project_position = position("project prompt layer");
    let nested_position = position("nested prompt layer");
    let environment_position = system_text
        .iter()
        .position(|text| text.starts_with("Date: "))
        .unwrap();
    assert!(global_position < project_position);
    assert!(project_position < nested_position);
    assert!(nested_position < environment_position);
    assert!(
        system_text
            .iter()
            .all(|text| !text.contains("sibling prompt layer"))
    );
    assert!(
        system_text.iter().any(|text| {
            text.contains(&format!("CWD: {}", canonical_working_directory.display()))
        })
    );
    assert!(system_text.iter().any(|text| text.contains(revision_line)));
}

#[tokio::test]
async fn generation_sends_project_instruction_layers_after_the_base_prompt() {
    let fixture = project_instruction_fixture().await;

    let preview = fixture
        .runtime
        .prompt_context(
            fixture.project,
            fixture.seat,
            PromptContextOptions::default(),
        )
        .await
        .unwrap();
    let project_layers = preview
        .layers
        .iter()
        .filter(|layer| layer.kind == PromptLayerKind::ProjectInstructions)
        .map(|layer| layer.content.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        project_layers,
        ["project prompt layer", "nested prompt layer"]
    );
    assert!(
        preview
            .combined_prompt
            .contains(&fixture.canonical_working_directory.display().to_string())
    );
    assert!(!preview.combined_prompt.contains("sibling prompt layer"));
    let cwd_revision = fixture
        .runtime
        .store_call(move |store| store.seat_working_directory(fixture.project, fixture.seat))
        .await
        .unwrap()
        .revision;
    let revision_line = format!("CWD revision: {cwd_revision}");
    assert!(preview.combined_prompt.contains(&revision_line));

    let task = TaskId::new();
    fixture
        .runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: fixture.project,
            task,
            title: "Prompt composition".into(),
            queue_item: QueueItemId::new(),
            owner: fixture.seat,
        })
        .await
        .unwrap();

    fixture
        .runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(fixture.project, None, None).unwrap(),
            fixture.seat,
            MessageId::new(),
            "inspect prompt composition",
            Some(16),
        ))
        .await
        .unwrap();

    let system_text = captured_system_text(&fixture.requests);
    assert_project_instruction_order(
        &system_text,
        &fixture.canonical_working_directory,
        &revision_line,
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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

    let (messages, warnings) = runtime
        .prompt_instruction_messages(project, seat, false)
        .await
        .unwrap();
    assert_eq!(warnings, Vec::<String>::new());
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
#[allow(clippy::too_many_lines)]
async fn generation_persists_truncation_warnings_without_input_loss_or_prompt_reinjection() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let data_dir = root.path().join("data");
    tokio::fs::create_dir_all(&project_root).await.unwrap();
    tokio::fs::create_dir_all(&data_dir).await.unwrap();
    tokio::fs::write(
        data_dir.join("AGENTS.md"),
        format!(
            "a{}",
            "é".repeat(crate::prompt_context::MAX_INSTRUCTION_BYTES / 2)
        ),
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
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &data_dir,
        Arc::new(WarningBoundaryProvider {
            capture: PromptCaptureProvider {
                requests: requests.clone(),
            },
            entered: entered.clone(),
            release: release.clone(),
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
    let run = RunId::new();
    let command_id = CommandId::new();
    let attempt = AttemptId::new();
    let message_id = MessageId::new();
    let command = move || {
        generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Preserve this exact request.\nIncluding the second line.",
            Some(16),
        )
    };
    let submission = tokio::spawn({
        let runtime = runtime.clone();
        let command = command();
        async move { runtime.submit(command).await }
    });
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    // Read through the same verified public page API used by App and CLI while
    // the provider is paused at entry, before it can produce any output.
    let visible = runtime
        .transcript_content_page(project, run, None, 100, 65536)
        .await
        .unwrap();
    assert_eq!(
        visible
            .blocks
            .iter()
            .filter(|block| crate::prompt_context::is_instruction_warning(&block.message))
            .count(),
        2
    );
    release.notify_one();
    submission.await.unwrap().unwrap();
    // Ordinary command replay must neither dispatch again nor append warnings.
    runtime.submit(command()).await.unwrap();
    let history = runtime.load_transcript_history(run).await.unwrap();
    let warnings = history
        .iter()
        .filter(|message| crate::prompt_context::is_instruction_warning(message))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(warnings.len(), 2);
    let warning_text = serde_json::to_string(&warnings).unwrap();
    assert!(warning_text.contains("global instructions (AGENTS.md)"));
    assert!(warning_text.contains("project instructions (AGENTS.md)"));
    assert!(warning_text.contains("32 KiB (32768-byte)"));
    assert!(!warning_text.contains(&root.path().display().to_string()));
    assert!(!warning_text.contains("must not silently disappear"));
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            !requests[0]
                .iter()
                .any(crate::prompt_context::is_instruction_warning)
        );
        assert!(requests[0].iter().flat_map(Message::content).any(|block| {
            matches!(block, ContentBlock::Text { text } if text == &format!("a{}", "é".repeat(crate::prompt_context::MAX_INSTRUCTION_BYTES / 2 - 1)))
        }));
    }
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
    reopened.submit(command()).await.unwrap();
    let reopened_history = reopened.load_transcript_history(run).await.unwrap();
    assert_eq!(
        reopened_history
            .iter()
            .filter(|message| crate::prompt_context::is_instruction_warning(message))
            .cloned()
            .collect::<Vec<_>>(),
        warnings
    );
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

#[tokio::test]
async fn warning_persistence_failure_prevents_provider_dispatch() {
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
    let (project, seat) = create_prompt_project(&runtime, Some(project_root)).await;
    let task = TaskId::new();
    create_prompt_task_with_input(
        &runtime,
        project,
        seat,
        task,
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: "hi".into() }],
        )],
    )
    .await;
    // A regular file at the transcript directory makes only transcript artifact
    // persistence fail. Admission and the authored input remain available.
    let project_artifacts = root.path().join("artifacts").join(project.to_string());
    tokio::fs::create_dir_all(&project_artifacts).await.unwrap();
    tokio::fs::write(project_artifacts.join("transcripts"), b"not a directory")
        .await
        .unwrap();
    let error = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "hi",
            Some(16),
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(error, RuntimeError::ArtifactWriteCause(_)),
        "{error:?}"
    );
    assert!(requests.lock().unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
