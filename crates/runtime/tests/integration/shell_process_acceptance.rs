//! Stopping a shell command must stop everything it started.

use hull_core::{
    ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolOutcome,
};
use hull_providers::RouteId;
use hull_runtime::{
    Runtime, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::{fs, path::PathBuf, sync::Arc, time::Duration};

/// Starts a long child in the command's process group and records both process IDs.
const SPAWN: &str = "/bin/sleep 30 & echo $! > child.pid; echo $$ > shell.pid; wait";

/// Kills a process the test expected Hull to stop or to leave behind.
struct KillOnDrop(PathBuf);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(pid) = fs::read_to_string(&self.0) {
            let _test_result = std::process::Command::new("/bin/kill")
                .args(["-KILL", pid.trim()])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

struct Harness {
    root: tempfile::TempDir,
    project: ProjectId,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    route: RouteId,
    owner: SeatId,
    task: TaskId,
}

impl Harness {
    /// A Runtime whose one seat calls the shell once with `arguments`.
    async fn new(arguments: serde_json::Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn("call", "shell", arguments),
            text_turn("tool result observed"),
        ]));
        let route = RouteId::from("shell-route");
        let (routes, providers) = crate::scripted_registry(
            route.clone(),
            "shell-provider",
            "shell-model",
            provider.clone(),
        );
        let environment = hull_runtime::capture_login_shell_environment(
            std::path::Path::new("/bin/sh"),
            vec![("HOME".into(), root.path().as_os_str().to_owned())],
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        let runtime = Runtime::open_with_tools(
            root.path(),
            routes,
            providers,
            vec![ToolRegistration::project_shell(project)],
            Some(environment),
        )
        .await
        .unwrap();
        let (owner, task) = (SeatId::new(), TaskId::new());
        runtime
            .create_project(project, "shell".into(), root.path().to_path_buf())
            .await
            .unwrap();
        runtime
            .create_seat(project, owner, "Owner".into(), "implementer".into())
            .await
            .unwrap();
        runtime
            .create_task(project, task, "run a command".into(), owner)
            .await
            .unwrap();
        Self {
            root,
            project,
            runtime,
            provider,
            route,
            owner,
            task,
        }
    }

    fn generate(
        &self,
        run: RunId,
    ) -> impl Future<Output = Result<(), hull_runtime::RuntimeError>> + Send + 'static {
        let runtime = self.runtime.clone();
        let (project, task, owner) = (self.project, self.task, self.owner);
        let route = self.route.clone();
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
                    vec![Message::from_text(Role::User, "run it")],
                    None,
                )
                .await
        }
    }

    /// The shell's result, as the model received it.
    fn result(&self) -> Option<ToolOutcome> {
        self.provider.requests(|requests| {
            requests
                .iter()
                .flat_map(|request| &request.messages)
                .flat_map(Message::content)
                .find_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                    _ => None,
                })
        })
    }

    async fn wait_for_pid(&self, name: &str) -> String {
        let path = self.root.path().join(name);
        crate::eventually(Duration::from_secs(30), "the command did not start", || {
            fs::read_to_string(&path).is_ok_and(|pid| pid.ends_with('\n'))
        })
        .await;
        fs::read_to_string(path).unwrap().trim().to_owned()
    }
}

async fn wait_for_exit(pid: &str) {
    crate::eventually(
        Duration::from_secs(30),
        "the process group must be terminated",
        || {
            !std::process::Command::new("/bin/kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        },
    )
    .await;
}

#[tokio::test]
async fn cancelling_a_run_kills_the_commands_process_group() {
    let h = Harness::new(serde_json::json!({ "command": SPAWN })).await;
    let _cleanup = KillOnDrop(h.root.path().join("child.pid"));
    let run = RunId::new();
    let generation = tokio::spawn(h.generate(run));
    let shell = h.wait_for_pid("shell.pid").await;
    let child = h.wait_for_pid("child.pid").await;
    h.runtime.cancel(run).await.unwrap();
    let _generate_result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("generation must finish after cancellation")
        .unwrap();
    wait_for_exit(&shell).await;
    wait_for_exit(&child).await;
    assert_eq!(h.provider.request_count(), 1);
    let record = h.runtime.run_record(Some(h.project), run).await.unwrap();
    assert_eq!(record.unwrap().state, hull_core::RunState::Cancelled);
}

#[tokio::test]
async fn timeout_kills_the_process_group_and_reports_an_error() {
    let h = Harness::new(serde_json::json!({ "command": SPAWN, "timeout_seconds": 4 })).await;
    let _cleanup = KillOnDrop(h.root.path().join("child.pid"));
    tokio::time::timeout(Duration::from_secs(30), h.generate(RunId::new()))
        .await
        .expect("the timeout must end the command")
        .unwrap();
    assert!(
        matches!(h.result(), Some(ToolOutcome::Error { ref code, .. }) if code == "process_timeout"),
        "{:?}",
        h.result()
    );
    wait_for_exit(&h.wait_for_pid("child.pid").await).await;
}

#[tokio::test]
async fn a_descendant_holding_the_pipes_is_reported_as_an_unknown_outcome() {
    // The parent exits only after its child has left the process group, holding the pipes.
    let command = r#"/usr/bin/python3 -c '
import os, time
read, write = os.pipe()
if os.fork() == 0:
    os.setsid()
    with open("detached.pid", "w") as marker:
        marker.write(str(os.getpid()))
    os.write(write, b"1")
    time.sleep(30)
    os._exit(0)
os.read(read, 1)
'"#;
    let h = Harness::new(serde_json::json!({ "command": command })).await;
    let _cleanup = KillOnDrop(h.root.path().join("detached.pid"));
    tokio::time::timeout(Duration::from_secs(25), h.generate(RunId::new()))
        .await
        .expect("the drain deadline must not wait for the detached process")
        .unwrap();
    assert!(
        matches!(h.result(), Some(ToolOutcome::Error { ref code, .. }) if code == "outcome_unknown"),
        "{:?}",
        h.result()
    );
}
