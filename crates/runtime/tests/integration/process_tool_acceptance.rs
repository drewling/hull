mod cancellation;
mod limits;
mod timeouts;

use hull_core::{Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolOutcome};
use hull_providers::RouteId;
use hull_runtime::{
    ProcessLimits, Runtime, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::{
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

const TOOL_CALL_ID: &str = "qa-process-call";

struct DetachedChildCleanup(std::path::PathBuf);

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

fn process_is_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

async fn wait_for_process_exit(pid: u32) {
    crate::eventually(
        Duration::from_secs(30),
        "process-group cancellation must terminate the same-group grandchild",
        || !process_is_alive(pid),
    )
    .await;
}

struct Harness {
    _root: tempfile::TempDir,
    project: ProjectId,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    route: RouteId,
    owner: SeatId,
    task: TaskId,
}

/// A Runtime whose one tool, `qa.process`, runs `executable` in the project under `root`.
async fn harness(
    root: tempfile::TempDir,
    project: ProjectId,
    executable: impl Into<std::path::PathBuf>,
    args: Vec<String>,
    timeout: Duration,
    input: &str,
) -> Harness {
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let limits = ProcessLimits {
        timeout,
        max_input_bytes: 1024,
        max_output_bytes: 1024,
        max_fixed_args_bytes: 64 * 1024,
        max_fixed_args_count: 64,
    };
    let registration = ToolRegistration::bounded_process(
        project,
        &project_root,
        "qa.process",
        executable,
        args,
        limits,
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            TOOL_CALL_ID,
            "qa.process",
            serde_json::json!({ "input": input }),
        ),
        text_turn("tool result observed"),
    ]));
    let route = RouteId::from("qa-process-route");
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "qa-process-provider",
        "qa-process-model",
        provider.clone(),
    );
    let runtime = Runtime::open_with_tools(
        root.path(),
        routes,
        providers,
        vec![registration],
        Some(
            hull_runtime::capture_login_shell_environment(
                std::path::Path::new("/bin/sh"),
                vec![("HOME".into(), root.path().as_os_str().to_owned())],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap(),
        ),
    )
    .await
    .unwrap();
    let owner = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            project,
            "process acceptance project".into(),
            std::env::temp_dir(),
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
                    max_output_tokens: Some(64),
                },
                route,
                vec![Message::from_text(
                    Role::User,
                    "run the registered process tool",
                )],
                None,
            )
            .await
    }
}

/// The process tool's result, as the model received it.
fn observed_result(h: &Harness) -> Option<ToolOutcome> {
    h.provider.requests(|requests| {
        requests
            .iter()
            .flat_map(|request| &request.messages)
            .flat_map(Message::content)
            .find_map(|block| match block {
                hull_core::ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
    })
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
    let mut grandchild = std::process::Command::new("/bin/sleep")
        .arg("30")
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
