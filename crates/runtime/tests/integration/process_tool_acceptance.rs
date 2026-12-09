mod cancellation;
mod limits;
mod timeouts;

use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, Message, MessageId, ProjectId, ProviderCallId, Role, RunId, Scope, SeatId, TaskId,
    TokenUsage, ToolOutcome,
};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest,
    ProviderStream, Route, RouteId,
};
use hull_runtime::{ProcessLimits, ProviderRegistration, Runtime, ToolRegistration};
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

// Bespoke: pauses before its first event so the test can cancel while the tool call starts.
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

#[cfg(unix)]
struct DetachedChildCleanup(std::path::PathBuf);

#[cfg(unix)]
impl Drop for DetachedChildCleanup {
    fn drop(&mut self) {
        let Ok(pid) = fs::read_to_string(&self.0) else {
            return;
        };
        let _test_result = std::process::Command::new("/bin/kill")
            .args(["-KILL", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(unix)]
type ObservedProcess = u32;
#[cfg(windows)]
type ObservedProcess = std::os::windows::io::OwnedHandle;

fn observe_process(marker: &std::path::Path) -> ObservedProcess {
    let pid: u32 = fs::read_to_string(marker).unwrap().trim().parse().unwrap();
    assert!(pid > 1, "fixture must report its process ID");
    #[cfg(unix)]
    {
        pid
    }
    #[cfg(windows)]
    {
        crate::open_fixture_process(pid)
    }
}

async fn wait_for_process_exit(process: ObservedProcess) {
    crate::eventually(
        Duration::from_secs(10),
        "bounded process cleanup must terminate the fixture",
        || {
            #[cfg(unix)]
            {
                !process_is_alive(process)
            }
            #[cfg(windows)]
            {
                crate::fixture_process_has_exited(&process)
            }
        },
    )
    .await;
}

#[cfg(windows)]
fn fixture_command(action: &str, arguments: &[String]) -> (std::path::PathBuf, Vec<String>) {
    let args = [
        "--ignored",
        "--exact",
        "process_tool_acceptance::windows_fixture",
        "--nocapture",
        "--",
        action,
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(arguments.iter().cloned())
    .collect();
    (std::env::current_exe().unwrap(), args)
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "launched by the bounded-process acceptance scenarios"]
async fn windows_fixture() {
    use std::io::{Read, Write};

    let mut args = std::env::args_os().skip_while(|arg| arg != "--").skip(1);
    match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("profile") => print!("{}", std::env::var("USERPROFILE").unwrap()),
        Some("echo") => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).unwrap();
            std::io::stdout().write_all(&input).unwrap();
        }
        Some("mark") => fs::write(args.next().unwrap(), b"fixture launched").unwrap(),
        Some("wait") => tokio::time::sleep(Duration::from_secs(20)).await,
        _ => panic!("unknown fixture action"),
    }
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
                let wire_name = start_name.clone();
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
                        wire_name,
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
    );
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![route_config],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA process provider".into(),
            adapter: provider.clone(),
        }],
        vec![registration],
        Some(crate::fixture_shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    let owner = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            project,
            "process acceptance project".into(),
            root.path().join("project"),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, owner, "Process owner".into(), "implementer".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "run authorized process tool".into(), owner)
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

fn generate_command(
    h: &Harness,
    run: RunId,
) -> impl std::future::Future<Output = Result<(), hull_runtime::RuntimeError>> + Send + 'static {
    let runtime = h.runtime.clone();
    let task = h.task;
    let project = h.project;
    let owner = h.owner;
    let route = h.route.clone();
    async move {
        runtime
            .generate(
                owner,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route,
                    max_output_tokens: Some(64),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: "run the registered process tool".into(),
                    }],
                )],
                None,
            )
            .await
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
    readiness: std::net::SocketAddr,
) -> Vec<String> {
    vec![
        "--ignored".into(),
        "--exact".into(),
        "process_tool_acceptance::child_process_checkpoint_waits_for_parent_cancel".into(),
        "--nocapture".into(),
        "--".into(),
        marker.to_string_lossy().into_owned(),
        grandchild_pid.to_string_lossy().into_owned(),
        readiness.to_string(),
    ]
}

async fn wait_for_checkpoint(readiness: &tokio::net::TcpListener) {
    tokio::time::timeout(Duration::from_secs(30), readiness.accept())
        .await
        .expect("child and grandchild did not reach their checkpoint")
        .expect("could not accept checkpoint notification");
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
    let readiness = args
        .get(2)
        .expect("parent must pass a readiness address after --");
    #[cfg(unix)]
    let (executable, args) = (std::path::PathBuf::from("/bin/sleep"), vec!["30".into()]);
    #[cfg(windows)]
    let (executable, args) = fixture_command("wait", &[]);
    let mut grandchild = std::process::Command::new(executable)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    fs::write(grandchild_pid_path, grandchild.id().to_string()).unwrap();
    fs::write(marker, std::process::id().to_string()).unwrap();
    let address = readiness.to_str().unwrap();
    let _connection = tokio::net::TcpStream::connect(address).await.unwrap();
    std::future::pending::<()>().await;
    let _test_result = grandchild.wait();
}
