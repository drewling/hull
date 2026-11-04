use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, CommandId, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage, ToolOutcome,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProcessLimits, ProviderRegistration, Runtime, RuntimeCommand, RuntimeError, ToolRegistration,
};
use hull_store::Store;
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const TOOL_CALL_ID: &str = "qa-process-call";
const TEST_MAX_FIXED_ARGS_BYTES: usize = 64 * 1024;
const TEST_MAX_FIXED_ARGS_COUNT: usize = 64;

#[derive(Clone)]
struct ProcessPlan {
    tool_name: String,
    arguments: serde_json::Value,
}

struct ProcessProvider {
    calls: AtomicUsize,
    plan: ProcessPlan,
    observed_result: Arc<Mutex<Option<ToolOutcome>>>,
    gate: Option<Arc<ProviderGate>>,
}

struct ProviderGate {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

struct DetachedChildCleanup(std::path::PathBuf);

impl Drop for DetachedChildCleanup {
    fn drop(&mut self) {
        let Ok(pid) = fs::read_to_string(&self.0) else {
            return;
        };
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status();
    }
}

fn process_is_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

async fn wait_for_process_exit(pid: u32) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while process_is_alive(pid) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("process-group cancellation must terminate the same-group grandchild");
}

impl ProviderGate {
    fn new() -> Self {
        Self {
            started: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        }
    }
}

impl Provider for ProcessProvider {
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
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        let plan = self.plan.clone();
        let observed_result = self.observed_result.clone();
        let gate = self.gate.clone();
        Box::pin(async move {
            if turn == 0 {
                assert!(
                    request
                        .tools()
                        .iter()
                        .any(|tool| tool.name == plan.tool_name)
                );
                let provider_call_id = ProviderCallId::new(TOOL_CALL_ID).unwrap();
                let fragment = serde_json::to_string(&plan.arguments).unwrap();
                let start_call_id = provider_call_id.clone();
                let complete_call_id = provider_call_id;
                let start_name = plan.tool_name.clone();
                let complete_name = plan.tool_name;
                let arguments = plan.arguments;
                let start = stream::once(async move {
                    if let Some(gate) = gate {
                        gate.started.notify_one();
                        gate.release.notified().await;
                    }
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: start_call_id,
                        name: start_name,
                    })
                });
                let remainder = stream::iter(vec![
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id: complete_call_id,
                        name: complete_name,
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 4,
                        output: 2,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ]);
                Ok(Box::pin(start.chain(remainder)) as ProviderStream)
            } else {
                let result = request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .find_map(|block| match block {
                        hull_core::ContentBlock::ToolResult(result) => {
                            Some(result.outcome().clone())
                        }
                        _ => None,
                    });
                *observed_result.lock().unwrap() = result;
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("tool result observed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

struct Harness {
    _root: tempfile::TempDir,
    project: ProjectId,
    runtime: Runtime,
    provider: Arc<ProcessProvider>,
    route: RouteId,
    owner: SeatId,
    task: TaskId,
}

async fn harness(
    root: tempfile::TempDir,
    project: ProjectId,
    tool_name: &str,
    arguments: serde_json::Value,
    registration: ToolRegistration,
    gate: Option<Arc<ProviderGate>>,
) -> Harness {
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let provider = Arc::new(ProcessProvider {
        calls: AtomicUsize::new(0),
        plan: ProcessPlan {
            tool_name: tool_name.into(),
            arguments,
        },
        observed_result: Arc::new(Mutex::new(None)),
        gate,
    });
    let route = RouteId::from("qa-process-route");
    let provider_id = ProviderId::from("qa-process-provider");
    let route_config = Route::new(
        route.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "qa-process-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.path().join("artifacts"),
        vec![route_config],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA process provider".into(),
            adapter: provider.clone(),
        }],
        vec![registration],
    )
    .unwrap();
    let owner = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "process acceptance project".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Process owner".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "run authorized process tool".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    Harness {
        _root: root,
        project,
        runtime,
        provider,
        route,
        owner,
        task,
    }
}

fn generate_command(h: &Harness, run: RunId, attempt: AttemptId) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id: CommandId::new(),
        run,
        attempt,
        task: h.task,
        scope: Scope::new(h.project, None, None).unwrap(),
        owner: h.owner,
        route: h.route.clone(),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/process.toml").unwrap(),
            ContentHash::sha256(b"process route revision"),
        ),
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![hull_core::ContentBlock::Text {
                text: "run the registered process tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    }
}

fn process_registration(
    project: ProjectId,
    root: &std::path::Path,
    name: &str,
    executable: impl Into<std::path::PathBuf>,
    args: Vec<String>,
    limits: ProcessLimits,
) -> ToolRegistration {
    ToolRegistration::bounded_process(project, root, name, executable, args, limits).unwrap()
}

#[tokio::test]
async fn public_runtime_process_uses_fixed_executable_and_stdin_and_returns_output() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/bin/cat",
        Vec::new(),
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":"plain stdin; not a command"}),
        registration,
        None,
    ))
    .await;
    let receipt = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await
        .unwrap();
    assert!(receipt.last_cursor.is_some());
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text } if text.contains("plain stdin; not a command")
        ))
    ));
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled { outcome: ToolOutcome::Success { content }, .. }
            if content.iter().any(|block| matches!(block, hull_core::ContentBlock::Text { text } if text.contains("plain stdin; not a command")))
    )));
}

#[tokio::test]
async fn public_runtime_process_executes_fixed_argument_above_previous_ceiling() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let argument = "x".repeat(8 * 1024 + 1);
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        "/usr/bin/printf",
        vec!["<%.1s>".into(), argument],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 16 * 1024,
            max_fixed_args_bytes: 16 * 1024,
            max_fixed_args_count: 2,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;

    h.runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await
        .unwrap();

    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text } if text.contains("<x>")
        ))
    ));
}

#[tokio::test]
async fn public_runtime_process_output_limit_is_a_recorded_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/usr/bin/printf",
        vec!["0123456789abcdef".into()],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 8,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        result.is_ok(),
        "bounded output failure should be returned as a tool result"
    );
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "process_output_limit"
    ));
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled { outcome: ToolOutcome::Error { code, .. }, .. }
            if code == "process_output_limit"
    )));
}

#[tokio::test]
async fn public_runtime_process_input_limit_rejects_before_launch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let side_effect = root.path().join("must-not-exist");
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        "/usr/bin/touch",
        vec![side_effect.to_string_lossy().into_owned()],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":"too long"}),
        registration,
        None,
    ))
    .await;
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        result.is_ok(),
        "task submission should return its receipt before tool dispatch validates the process input"
    );
    assert!(
        !side_effect.exists(),
        "oversized input must not start the command"
    );
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(
        !events
            .iter()
            .any(|event| matches!(&event.event, hull_core::DomainEvent::EffectIntent { .. }))
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "invalid_tool_arguments"
    ));
}

#[tokio::test]
async fn public_runtime_process_timeout_is_unknown_and_returns_promptly() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/bin/sleep",
        vec!["10".into()],
        ProcessLimits {
            timeout: Duration::from_millis(150),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    let started = Instant::now();
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "timeout must terminate promptly"
    );
    assert!(
        matches!(result, Err(RuntimeError::EffectOutcomeUncertain)),
        "an uncertain timed-out effect must not be reported as successful generation"
    );
    let events = h
        .runtime
        .events_after(h.project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
}

#[tokio::test]
async fn public_runtime_timeout_kills_same_group_grandchild_and_persists_unknown() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let marker = root.path().join("timeout-child-started");
    let grandchild_pid_path = root.path().join("timeout-grandchild.pid");
    let executable = std::env::current_exe().unwrap();
    let child_args = child_checkpoint_args(&marker, &grandchild_pid_path);
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        executable,
        child_args,
        ProcessLimits {
            timeout: Duration::from_secs(4),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let started = Instant::now();
    let generation = tokio::spawn({
        let runtime = h.runtime.clone();
        let command = generate_command(&h, RunId::new(), AttemptId::new());
        async move { runtime.submit(command).await }
    });
    wait_for_checkpoint(&marker, &grandchild_pid_path).await;
    let result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("timeout should terminate the whole process group promptly")
        .unwrap();
    assert!(result.is_err(), "timed-out effect must not return success");
    assert!(started.elapsed() < Duration::from_secs(30));
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_path)
        .unwrap()
        .parse()
        .unwrap();
    wait_for_process_exit(grandchild_pid).await;
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
    drop(cleanup);
}

#[tokio::test]
async fn public_runtime_process_drain_deadline_marks_detached_descendant_unknown() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let child_pid_path = root.path().join("detached-child.pid");
    let python = if std::path::Path::new("/usr/bin/python3").is_file() {
        "/usr/bin/python3"
    } else {
        "/opt/homebrew/bin/python3"
    };
    let script = concat!(
        "import os, sys, time\n",
        "ready_read, ready_write = os.pipe()\n",
        "pid = os.fork()\n",
        "if pid == 0:\n",
        "    os.close(ready_read)\n",
        "    os.setsid()\n",
        "    with open(sys.argv[1], 'w') as marker:\n",
        "        marker.write(str(os.getpid()))\n",
        "    os.write(ready_write, b'1')\n",
        "    os.close(ready_write)\n",
        "    time.sleep(30)\n",
        "    os._exit(0)\n",
        "os.close(ready_write)\n",
        "ready = os.read(ready_read, 1)\n",
        "os.close(ready_read)\n",
        "if ready != b'1': os._exit(3)\n",
        "os._exit(0)\n"
    );
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        python,
        vec![
            "-c".into(),
            script.into(),
            child_pid_path.to_string_lossy().into_owned(),
        ],
        ProcessLimits {
            // The deadline includes process startup. Leave scheduler contention room so the
            // child can fork and record its pid before the drain deadline is exercised.
            timeout: Duration::from_secs(2),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    let cleanup = DetachedChildCleanup(child_pid_path.clone());
    let run = RunId::new();
    let started = Instant::now();
    let generation = tokio::spawn({
        let runtime = h.runtime.clone();
        let command = generate_command(&h, run, AttemptId::new());
        async move { runtime.submit(command).await }
    });
    tokio::time::timeout(Duration::from_secs(20), async {
        while !child_pid_path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("setsid descendant should start and record its pid");
    let result = tokio::time::timeout(Duration::from_secs(20), generation)
        .await
        .expect("drain deadline must not wait for detached descendant to exit")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        matches!(result, Err(RuntimeError::EffectOutcomeUncertain)),
        "unfinished descendant pipes must not be a success"
    );
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
    drop(cleanup);
}

#[tokio::test]
async fn public_cancel_kills_started_process_and_persists_unknown_effect() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let marker = root.path().join("child-started");
    let grandchild_pid_path = root.path().join("cancel-grandchild.pid");
    fs::create_dir_all(root.path().join("project")).unwrap();
    let executable = std::env::current_exe().unwrap();
    let child_args = child_checkpoint_args(&marker, &grandchild_pid_path);
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        executable,
        child_args,
        ProcessLimits {
            timeout: Duration::from_secs(10),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let run = RunId::new();
    let attempt = AttemptId::new();
    let runtime = h.runtime.clone();
    let generation_command = generate_command(&h, run, attempt);
    let generate = tokio::spawn(async move { runtime.submit(generation_command).await });

    wait_for_checkpoint(&marker, &grandchild_pid_path).await;
    let cancel_started = Instant::now();
    h.runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    assert!(cancel_started.elapsed() < Duration::from_secs(30));
    let _generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation must finish after process cancellation")
        .unwrap();
    let child_pid: i32 = fs::read_to_string(&marker).unwrap().parse().unwrap();
    let child_still_exists = std::process::Command::new("/bin/kill")
        .args(["-0", &child_pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(
        !child_still_exists,
        "cancel must reap the launched child process"
    );
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_path)
        .unwrap()
        .parse()
        .unwrap();
    wait_for_process_exit(grandchild_pid).await;
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::RunTransitioned {
            state: hull_core::RunState::Cancelled,
            ..
        }
    )));
    drop(cleanup);
}

fn child_checkpoint_args(
    marker: &std::path::Path,
    grandchild_pid: &std::path::Path,
) -> Vec<String> {
    vec![
        "--ignored".into(),
        "--exact".into(),
        "child_process_checkpoint_waits_for_parent_cancel".into(),
        "--nocapture".into(),
        "--".into(),
        marker.to_string_lossy().into_owned(),
        grandchild_pid.to_string_lossy().into_owned(),
    ]
}

async fn wait_for_checkpoint(marker: &std::path::Path, grandchild_pid: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !marker.exists() || !grandchild_pid.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("child and same-group grandchild must reach their checkpoint before termination");
}

#[tokio::test]
async fn public_cancel_before_provider_tool_proposal_prevents_effect_intent_and_process_launch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let side_effect = root.path().join("must-not-exist");
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        "/usr/bin/touch",
        vec![side_effect.to_string_lossy().into_owned()],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let gate = Arc::new(ProviderGate::new());
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        Some(gate.clone()),
    ))
    .await;
    let run = RunId::new();
    let generation_command = generate_command(&h, run, AttemptId::new());
    let runtime = h.runtime.clone();
    let generate = tokio::spawn(async move { runtime.submit(generation_command).await });

    tokio::time::timeout(Duration::from_secs(30), gate.started.notified())
        .await
        .expect("provider must reach the gated proposal boundary");
    h.runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    let generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation should finish after cancellation")
        .unwrap();
    assert!(generate_result.is_err());
    assert!(
        !side_effect.exists(),
        "cancelled proposal must not launch the process"
    );
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(
        !events
            .iter()
            .any(|event| matches!(&event.event, hull_core::DomainEvent::EffectIntent { .. }))
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[ignore = "launched as a child process by public_cancel_kills_started_process_and_persists_unknown_effect"]
async fn child_process_checkpoint_waits_for_parent_cancel() {
    let args = std::env::args_os()
        .skip_while(|arg| arg != "--")
        .skip(1)
        .collect::<Vec<_>>();
    let marker = args
        .first()
        .expect("parent must pass a marker path after --");
    let grandchild_pid_path = args
        .get(1)
        .expect("parent must pass a grandchild pid path after --");
    let mut grandchild = std::process::Command::new("/bin/sleep")
        .arg("30")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    fs::write(grandchild_pid_path, grandchild.id().to_string()).unwrap();
    fs::write(marker, std::process::id().to_string()).unwrap();
    tokio::select! {
        () = std::future::pending::<()>() => {},
        () = tokio::time::sleep(Duration::from_secs(30)) => {},
    }
    let _ = grandchild.wait();
}
