use super::*;
use futures_util::stream;
use hull_core::ProviderCallId;

#[derive(Clone)]
enum Script {
    StartReadCancel,
    LargeFailure,
    StartThenFinish,
    ReadExisting(String),
}

struct ShellToolProvider {
    calls: Arc<AtomicUsize>,
    script: Script,
    observed: Arc<Mutex<Vec<ToolOutcome>>>,
    task_id: Arc<Mutex<Option<String>>>,
}

impl Provider for ShellToolProvider {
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
        let calls = self.calls.clone();
        let script = self.script.clone();
        let observed = self.observed.clone();
        let task_id = self.task_id.clone();
        Box::pin(async move {
            let invocation = calls.fetch_add(1, Ordering::SeqCst);
            let previous = latest_tool_outcome(&request);
            if let Some(outcome) = previous.as_ref() {
                if let Some(id) = task_id_from_outcome(outcome) {
                    *task_id.lock().unwrap() = Some(id);
                }
                observed.lock().unwrap().push(outcome.clone());
            }

            let arguments =
                scripted_shell_arguments(&script, invocation, previous.as_ref(), &task_id).await?;

            let Some(arguments) = arguments else {
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            };
            let name = request
                .tools()
                .iter()
                .find(|tool| tool.name == "shell")
                .ok_or(ProviderError::Protocol)?
                .name
                .clone();
            let provider_call_id = ProviderCallId::new(format!("shell-background-{invocation}"))
                .map_err(|_| ProviderError::Protocol)?;
            let events = vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index: 0,
                    fragment: arguments.to_string(),
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name,
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ];
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

async fn scripted_shell_arguments(
    script: &Script,
    invocation: usize,
    previous: Option<&ToolOutcome>,
    task_id: &Arc<Mutex<Option<String>>>,
) -> Result<Option<serde_json::Value>, ProviderError> {
    let arguments = match (script, invocation) {
        (Script::StartReadCancel, 0) => Some(serde_json::json!({
            "action": "start",
            "command": "printf x >> launches.txt; printf 'ready\\n'; sleep 30 & wait"
        })),
        (Script::StartReadCancel, 1) => {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let id = task_id
                .lock()
                .unwrap()
                .clone()
                .ok_or(ProviderError::Protocol)?;
            Some(serde_json::json!({
                "action": "read",
                "task_id": id,
                "max_bytes": 65_536
            }))
        }
        (Script::StartReadCancel, 2) => {
            let id = task_id
                .lock()
                .unwrap()
                .clone()
                .ok_or(ProviderError::Protocol)?;
            Some(serde_json::json!({"action": "cancel", "task_id": id}))
        }
        (Script::LargeFailure, 0) => Some(serde_json::json!({
            "action": "start",
            "command": "head -c 100000 /dev/zero | tr '\\000' x; printf 'stdout-end\\n'; printf 'stderr-end\\n' >&2; exit 7",
            "timeout_seconds": 60
        })),
        (Script::LargeFailure, 1) => {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let id = task_id
                .lock()
                .unwrap()
                .clone()
                .ok_or(ProviderError::Protocol)?;
            Some(serde_json::json!({"action": "read", "task_id": id, "max_bytes": 16}))
        }
        (Script::LargeFailure, 2) => {
            let id = task_id
                .lock()
                .unwrap()
                .clone()
                .ok_or(ProviderError::Protocol)?;
            let after_offset = previous
                .and_then(task_json)
                .and_then(|value| value.get("next_offset").and_then(serde_json::Value::as_u64))
                .ok_or(ProviderError::Protocol)?;
            Some(serde_json::json!({
                "action": "read",
                "task_id": id,
                "after_offset": after_offset,
                "max_bytes": 65_536
            }))
        }
        (Script::StartThenFinish, 0) => Some(serde_json::json!({
            "action": "start",
            "command": "printf x >> launches.txt; sleep 30",
            "timeout_seconds": 60
        })),
        (Script::ReadExisting(id), 0) => Some(serde_json::json!({"action": "read", "task_id": id})),
        _ => None,
    };
    Ok(arguments)
}

fn latest_tool_outcome(request: &ProviderRequest) -> Option<ToolOutcome> {
    request
        .messages()
        .iter()
        .rev()
        .flat_map(|message| message.content().iter().rev())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        })
}

fn task_json(outcome: &ToolOutcome) -> Option<serde_json::Value> {
    let ToolOutcome::Success { content } = outcome else {
        return None;
    };
    let text = content.iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text),
        _ => None,
    })?;
    serde_json::from_str(text).ok()
}

fn task_id_from_outcome(outcome: &ToolOutcome) -> Option<String> {
    task_json(outcome)?
        .get("task_id")?
        .as_str()
        .map(str::to_owned)
}

async fn create_project_and_task(
    runtime: &Runtime,
    project_root: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    std::fs::create_dir_all(project_root).unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "shell-background".into(),
            root: Some(project_root.to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "run shell work".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
}

fn runtime_with_shell(root: &std::path::Path, provider: Arc<dyn Provider>) -> Runtime {
    test_runtime_with_tools(root, provider, vec![ToolRegistration::project_shell()])
}

fn generate_shell_command(
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> RuntimeCommand {
    generate_command(
        CommandId::new(),
        run,
        AttemptId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "use the project shell",
        Some(128),
    )
}

#[tokio::test]
async fn background_shell_can_be_read_and_cancelled_without_waiting_for_process_exit() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(ShellToolProvider {
        calls: calls.clone(),
        script: Script::StartReadCancel,
        observed: observed.clone(),
        task_id: Arc::new(Mutex::new(None)),
    });
    let runtime = runtime_with_shell(root.path(), provider);
    create_project_and_task(&runtime, &project_root, project, seat, task).await;

    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.submit(generate_shell_command(project, seat, task, RunId::new())),
    )
    .await
    .expect("background start must not wait for the 30 second command")
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(
        std::fs::read_to_string(project_root.join("launches.txt")).unwrap(),
        "x"
    );
    {
        let observed = observed.lock().unwrap();
        assert_eq!(observed.len(), 3);
        let started = task_json(&observed[0]).unwrap();
        assert!(matches!(
            started["status"].as_str(),
            Some("queued" | "running")
        ));
        let read = task_json(&observed[1]).unwrap();
        assert_eq!(read["status"], "running");
        assert!(read["output"].as_str().unwrap().contains("ready"));
        let cancelled = task_json(&observed[2]).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["cleanup_complete"], true);
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn background_shell_queues_beyond_active_capacity_and_cancels_by_task_id() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = runtime_with_shell(
        root.path(),
        Arc::new(ShellToolProvider {
            calls: calls.clone(),
            script: Script::StartReadCancel,
            observed: observed.clone(),
            task_id: Arc::new(Mutex::new(None)),
        }),
    );
    create_project_and_task(&runtime, &project_root, project, seat, task).await;

    let shell_tasks = runtime.inner.shell_tasks.clone();
    let blocker_run = RunId::new();
    let blocker_owner = seat;
    let mut blockers = Vec::new();
    for _ in 0..shell::MAX_ACTIVE_TASKS {
        let blocker = shell_tasks
            .start(project, blocker_owner, blocker_run)
            .expect("register active blocker");
        let permit = shell_tasks
            .acquire_active_slot(&blocker.cancellation)
            .await
            .expect("acquire active blocker slot");
        shell_tasks
            .mark_running(&blocker.id, permit)
            .expect("start active blocker");
        blockers.push(blocker);
    }

    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.submit(generate_shell_command(project, seat, task, RunId::new())),
    )
    .await
    .expect("queued task remains responsive to read and cancel")
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert!(!project_root.join("launches.txt").exists());
    {
        let observed = observed.lock().unwrap();
        assert_eq!(observed.len(), 3);
        let started = task_json(&observed[0]).unwrap();
        assert_eq!(started["status"], "queued");
        let read = task_json(&observed[1]).unwrap();
        assert_eq!(read["task_id"], started["task_id"]);
        assert_eq!(read["status"], "queued");
        let cancelled = task_json(&observed[2]).unwrap();
        assert_eq!(cancelled["task_id"], started["task_id"]);
        assert_eq!(cancelled["status"], "cancelled");
    }

    for blocker in &blockers {
        shell_tasks.finish(
            &blocker.id,
            shell::ShellTaskCompletion {
                status: "completed",
                exit_code: None,
                detail: None,
                cleanup_complete: Some(true),
            },
        );
    }
    shell_tasks.finish_run(blocker_run).await;
    drop(blockers);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn background_shell_drains_large_output_and_reports_nonzero_exit_with_bounded_reads() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = runtime_with_shell(
        root.path(),
        Arc::new(ShellToolProvider {
            calls: calls.clone(),
            script: Script::LargeFailure,
            observed: observed.clone(),
            task_id: Arc::new(Mutex::new(None)),
        }),
    );
    create_project_and_task(&runtime, &project_root, project, seat, task).await;
    runtime
        .submit(generate_shell_command(project, seat, task, RunId::new()))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 4);
    {
        let observed = observed.lock().unwrap();
        assert_eq!(observed.len(), 3);
        let first_read = task_json(&observed[1]).unwrap();
        assert_eq!(first_read["status"], "failed");
        assert_eq!(first_read["exit_code"], 7);
        assert!(first_read["output"].as_str().unwrap().len() <= 16);
        let remaining = task_json(&observed[2]).unwrap();
        let output = remaining["output"].as_str().unwrap();
        assert!(output.len() <= 64 * 1024);
        assert!(first_read["gap"].as_bool().unwrap() || remaining["gap"].as_bool().unwrap());
        assert!(output.contains("stdout-end"));
        assert!(output.contains("stderr-end"));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn background_handle_after_runtime_restart_is_uncertain_and_not_relaunched() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let launch_log = project_root.join("launches.txt");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let task_id = Arc::new(Mutex::new(None));
    let runtime = runtime_with_shell(
        root.path(),
        Arc::new(ShellToolProvider {
            calls,
            script: Script::StartThenFinish,
            observed: Arc::new(Mutex::new(Vec::new())),
            task_id: task_id.clone(),
        }),
    );
    create_project_and_task(&runtime, &project_root, project, seat, task).await;
    let first_run = RunId::new();
    runtime
        .submit(generate_shell_command(project, seat, task, first_run))
        .await
        .unwrap();
    let old_handle = task_id.lock().unwrap().clone().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while std::fs::read_to_string(&launch_log).ok().as_deref() != Some("x") {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial background shell launch should be recorded before restart");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let restart_calls = Arc::new(AtomicUsize::new(0));
    let restarted = runtime_with_shell(
        root.path(),
        Arc::new(ShellToolProvider {
            calls: restart_calls.clone(),
            script: Script::ReadExisting(old_handle),
            observed: Arc::new(Mutex::new(Vec::new())),
            task_id: Arc::new(Mutex::new(None)),
        }),
    );
    let resumed_run = RunId::new();
    let _ = restarted
        .submit(generate_shell_command(project, seat, task, resumed_run))
        .await;

    let records = restarted
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(resumed_run)
        .unwrap();
    let unknown_reason = records.iter().find_map(|record| {
        record
            .message
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    ToolOutcome::Unknown { reason } => Some(reason.clone()),
                    _ => None,
                },
                _ => None,
            })
    });
    assert!(unknown_reason.as_deref().is_some_and(|reason| {
        reason.contains("uncertain") && reason.contains("not restarted")
    }));
    assert_eq!(restart_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read_to_string(launch_log).unwrap(),
        "x"
    );
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}
