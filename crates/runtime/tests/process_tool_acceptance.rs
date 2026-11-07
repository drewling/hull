#[path = "process_tool_acceptance/cancellation.rs"]
mod cancellation;
#[path = "process_tool_acceptance/limits.rs"]
mod limits;
#[path = "process_tool_acceptance/timeouts.rs"]
mod timeouts;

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
