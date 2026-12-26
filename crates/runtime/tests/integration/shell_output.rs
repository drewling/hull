use std::os::unix::fs::PermissionsExt;
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

use hull_core::{ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, Timestamp};
use hull_providers::RouteId;
use hull_runtime::{
    DeliverSeatMessageInput, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

fn tool_result(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => serde_json::from_str::<Value>(
            text.split_once("Retained output page: ")
                .map_or(text.as_str(), |(_, page)| page),
        )
        .ok()
        .filter(|value| value.get("task_id").is_some()),
        Value::Array(items) => items.iter().rev().find_map(tool_result),
        Value::Object(items) => items.values().find_map(tool_result),
        _ => None,
    }
}

fn request(socket: &mut std::net::TcpStream) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = socket.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "provider request ended early");
        bytes.extend_from_slice(&buffer[..count]);
        let Some(split) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&bytes[..split]);
        let length = head
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            })
            .unwrap();
        if bytes.len() >= split + 4 + length {
            return serde_json::from_slice(&bytes[split + 4..split + 4 + length]).unwrap();
        }
    }
}

fn response(socket: &mut std::net::TcpStream, body: &str) {
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn tool_call(index: usize, arguments: &Value) -> String {
    let event = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":format!("call-{index}"),"type":"function","function":{"name":"shell","arguments":arguments.to_string()}}]}}]});
    format!(
        "data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    )
}

async fn scripted_runtime(
    root: &std::path::Path,
    project: ProjectId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    scripted_runtime_with(root, project, provider, environment.into()).await
}

async fn scripted_runtime_with(
    root: &std::path::Path,
    project: ProjectId,
    provider: Arc<ScriptedProvider>,
    environment: hull_runtime::ShellEnvironmentState,
) -> Runtime {
    let project_root = root.join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let (routes, providers) =
        crate::scripted_registry("scripted", "scripted", "scripted", provider);
    let runtime = Runtime::open_with_tools(
        root,
        routes,
        providers,
        vec![ToolRegistration::project_shell(project)],
        environment,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), project_root)
        .await
        .unwrap();
    runtime
        .register_host_project_context(root, project)
        .await
        .unwrap();
    runtime
}

fn shell_access_provider(
    project: ProjectId,
    task_id: Arc<Mutex<Option<String>>>,
    gate_started: Arc<Notify>,
    release: Arc<Notify>,
) -> Arc<ScriptedProvider> {
    Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","command":"printf owner-output"}),
                ),
                1 => text_turn("Owner run finished"),
                2 => {
                    let task_id = task_id
                        .lock()
                        .expect("task id lock")
                        .clone()
                        .expect("owner shell task id");
                    tool_turn(
                        "shell",
                        "shell",
                        json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":0,"max_bytes":65536}),
                    )
                }
                _ => text_turn("Access check finished"),
            })
            .with_gate_at_call(1, gate_started, release),
    )
}

async fn create_project_shell_seat(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task_with_input(
            project,
            task,
            "Shell task".into(),
            seat,
            vec![Message::from_text(Role::User, "Check shell output access")],
        )
        .await
        .unwrap();
}

fn project_shell_message(
    seat: SeatId,
    project: ProjectId,
    task: TaskId,
    run: RunId,
) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        steer_busy: false,
        seat,
        message: Message::from_text(Role::User, "Check shell output access"),
        execution: SeatMessageExecution {
            run,
            work: Some((Scope::of_project(project), task)),
            max_output_tokens: Some(512),
        },
    }
}

async fn submit_project_shell_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> hull_runtime::RunHandle {
    runtime
        .send_to_seat(project_shell_message(seat, project, task, run))
        .await
        .unwrap()
}

fn last_tool_text(request: &Value) -> &str {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap()
}

fn continue_after_denied_read(
    socket: &mut std::net::TcpStream,
    request: &Value,
    project: ProjectId,
    task_id: &str,
    after_offset: u64,
) {
    assert!(
        last_tool_text(request).contains("different project"),
        "wrong-project read must be denied"
    );
    response(
        socket,
        &tool_call(
            2,
            &json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":after_offset,"max_bytes":65536}),
        ),
    );
}

/// Checks a long command's own result and returns its start, ahead of what was left out.
fn assert_first_page<'a>(request: &Value, result: &'a Value, fail: bool) -> &'a str {
    assert_eq!(result["status"], if fail { "failed" } else { "completed" });
    assert_eq!(result["has_more"], true);
    if fail {
        assert_eq!(result["exit_code"], 2);
        let last = last_tool_text(request);
        assert!(last.contains("unsuccessfully") && last.contains("Retained output page: "));
    }
    let output = result["output"].as_str().unwrap();
    assert!(output.starts_with("START🦀") && output.ends_with("END"));
    assert!(output.len() < 33 * 1024);
    let (head, rest) = output.split_once("\n[... ").unwrap();
    assert!(rest.starts_with(&format!("{} bytes left out", 100_012 - 32 * 1024)));
    head
}

fn shell_provider(
    listener: TcpListener,
    project: ProjectId,
    other: ProjectId,
    action: &'static str,
    fail: bool,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut task_id = String::new();
        let mut output = String::new();
        let mut completed = false;
        let mut first_after = 0;
        for index in 0..100 {
            let (mut socket, _) = listener.accept().unwrap();
            let request = request(&mut socket);
            if action == "run" && index == 2 {
                continue_after_denied_read(&mut socket, &request, project, &task_id, first_after);
                continue;
            }
            let arguments = if index == 0 {
                let suffix = if fail { "; exit 2" } else { "" };
                json!({"project_id":project,"action":action,"command":format!("printf a >> execution-count; printf 'START🦀'; head -c 100000 /dev/zero | tr '\\0' x; printf END{suffix}")})
            } else {
                let result = tool_result(&request).expect("shell result in provider context");
                if action == "run" && index == 1 {
                    output.push_str(assert_first_page(&request, &result, fail));
                    task_id = result["task_id"].as_str().unwrap().to_owned();
                    first_after = result["next_offset"].as_u64().unwrap();
                    completed = true;
                    response(
                        &mut socket,
                        &tool_call(
                            index,
                            &json!({"project_id":other,"action":"read","task_id":task_id}),
                        ),
                    );
                    continue;
                }
                if task_id.is_empty() {
                    task_id = result["task_id"].as_str().unwrap().to_owned();
                }
                let after_offset = if completed {
                    assert_eq!(result["gap"], false, "output must remain available");
                    output.push_str(result["output"].as_str().unwrap());
                    if output.contains("END") {
                        assert_eq!(result["has_more"], false);
                        response(
                            &mut socket,
                            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                        );
                        break;
                    }
                    result["next_offset"].as_u64().unwrap()
                } else {
                    completed = result["status"] == "completed";
                    0
                };
                json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":after_offset,"max_bytes":65536})
            };
            response(&mut socket, &tool_call(index, &arguments));
        }
        output
    })
}

const SHELL_OUTPUT_FILE_SIZE_LIMIT: libc::rlimit = libc::rlimit {
    rlim_cur: 1 << 20,
    rlim_max: 1 << 20,
};

async fn last_tool_outcome(
    runtime: &Runtime,
    project: Option<ProjectId>,
    run: RunId,
) -> hull_core::ToolOutcome {
    runtime
        .transcript_page(project, run, None, 100, 65536)
        .await
        .unwrap()
        .blocks
        .iter()
        .flat_map(|row| row.message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        })
        .unwrap()
}

fn shell_task_id_from(outcome: &hull_core::ToolOutcome) -> String {
    let hull_core::ToolOutcome::Success { content } = outcome else {
        panic!("owner shell start should return a task handle")
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("shell start should return its task page")
    };
    serde_json::from_str::<Value>(text).unwrap()["task_id"]
        .as_str()
        .unwrap()
        .to_owned()
}
#[tokio::test]
async fn concurrent_foreground_cancellation_reaps_child_without_replay() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell",
            "shell",
            json!({"project_id":project,"action":"run","command":"printf '%s' $$ > child-pid; printf x >> execution-count; exec /bin/sleep 30"}),
        ),
        text_turn("done"),
    ]));
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat(shell_message(&runtime, run))
        .await
        .unwrap();
    let marker = root.path().join("project/execution-count");
    crate::eventually(
        Duration::from_secs(10),
        "shell must finish its first write",
        || std::fs::read_to_string(&marker).is_ok_and(|value| value == "x"),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        let (first, second) = tokio::join!(runtime.cancel(run), runtime.cancel(run));
        first.unwrap();
        second.unwrap();
    })
    .await
    .expect("concurrent cancellation must finish");
    assert!(delivery.wait_for_completion().await.is_err());
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "x");
    let pid = std::fs::read_to_string(root.path().join("project/child-pid")).unwrap();
    assert!(
        !std::process::Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(provider.request_count(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn background_shell_output_can_be_read_from_the_start_after_large_output() {
    shell_output_can_be_reconstructed("start", false).await;
}

#[tokio::test]
async fn failed_foreground_output_can_be_continued_without_replaying_the_command() {
    shell_output_can_be_reconstructed("run", true).await;
}

#[tokio::test]
async fn another_project_seat_is_denied_a_live_shell_task_handle() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (owner, reader) = (SeatId::new(), SeatId::new());
    let (owner_task, reader_task) = (TaskId::new(), TaskId::new());
    let (owner_run, reader_run) = (RunId::new(), RunId::new());
    let gate_started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let shell_task_id = Arc::new(Mutex::new(None));
    let provider = shell_access_provider(
        project,
        shell_task_id.clone(),
        gate_started.clone(),
        release.clone(),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    create_project_shell_seat(&runtime, project, owner, owner_task).await;
    create_project_shell_seat(&runtime, project, reader, reader_task).await;

    let owner_delivery =
        submit_project_shell_run(&runtime, project, owner, owner_task, owner_run).await;
    let (started, completion) = (owner_delivery.admitted, owner_delivery.completion);
    started.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(10), gate_started.notified())
        .await
        .expect("owner run should pause after starting its background task");
    let owner_outcome = last_tool_outcome(&runtime, Some(project), owner_run).await;
    *shell_task_id.lock().unwrap() = Some(shell_task_id_from(&owner_outcome));

    let reader_result =
        submit_project_shell_run(&runtime, project, reader, reader_task, reader_run)
            .await
            .wait_for_completion()
            .await;
    release.notify_one();
    assert!(
        reader_result.is_ok(),
        "reader run should complete: {reader_result:?}"
    );
    assert!(
        completion.await.unwrap().is_ok(),
        "owner run should complete"
    );
    let reader_outcome = last_tool_outcome(&runtime, Some(project), reader_run).await;
    assert!(matches!(
        reader_outcome,
        hull_core::ToolOutcome::Denied { reason }
            if reason.contains("different project or seat generation")
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn shell_output_storage_failure_is_reported_without_replaying_the_command() {
    const CHILD_PROCESS: &str = "HULL_SHELL_OUTPUT_FAILURE_TEST_CHILD";
    if std::env::var_os(CHILD_PROCESS).is_none() {
        let temporary = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "shell_output_storage_failure_is_reported_without_replaying_the_command",
                "--nocapture",
            ])
            .env(CHILD_PROCESS, "1")
            .env("TMPDIR", temporary.path())
            .status()
            .unwrap();
        assert!(child.success(), "isolated storage failure scenario failed");
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell",
            "shell",
            json!({"project_id":project,"action":"run","command":"printf x >> execution-count; head -c 2097152 /dev/zero | tr '\\0' x"}),
        ),
        text_turn("done"),
    ]));
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    // SAFETY: This test runs in its own child process, so the process-wide limit cannot affect other tests.
    assert_ne!(
        unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) },
        libc::SIG_ERR
    );
    // SAFETY: The limit is scoped to the child process dedicated to this output-storage test.
    assert_eq!(
        unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &SHELL_OUTPUT_FILE_SIZE_LIMIT) },
        0
    );

    let run = RunId::new();
    let completed = runtime
        .send_to_seat(shell_message(&runtime, run))
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    assert!(completed.is_ok(), "output storage failure is a tool result");
    let outcome = last_tool_outcome(&runtime, None, run).await;
    assert!(matches!(
        outcome,
        hull_core::ToolOutcome::Error { code, message }
            if code == "shell_output_unavailable"
                && message.contains("output is incomplete")
                && message.contains("do not rerun the command")
    ));
    assert_eq!(provider.request_count(), 2);
    assert_eq!(
        std::fs::read_to_string(root.path().join("project/execution-count")).unwrap(),
        "x"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn shell_message(runtime: &Runtime, run: RunId) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        steer_busy: false,
        seat: runtime.hull_seat_id(),
        message: Message::from_text(Role::User, "Run shell"),
        execution: SeatMessageExecution {
            run,
            work: None,
            max_output_tokens: Some(512),
        },
    }
}

async fn shell_output_can_be_reconstructed(action: &'static str, fail: bool) {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = ProjectId::new();
    let other = ProjectId::new();
    let project_root = root.path().join("project");
    let other_root = root.path().join("other");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::create_dir(&other_root).unwrap();
    std::fs::write(root.path().join("provider-routes.json"), serde_json::to_vec(&json!({
        "default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "model":"test"}]
    })).unwrap()).unwrap();
    let server = shell_provider(listener, project, other, action, fail);
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = hull_runtime::open_project_free_host_runtime(root.path(), environment)
        .await
        .unwrap()
        .runtime;
    runtime
        .create_project(project, "Project".into(), project_root.clone())
        .await
        .unwrap();
    runtime
        .create_project(other, "Other".into(), other_root)
        .await
        .unwrap();
    let run = RunId::new();
    let result = runtime
        .send_to_seat(shell_message(&runtime, run))
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    assert!(result.is_ok(), "{result:?}");
    let output = server.join().unwrap();
    assert!(output.contains("START🦀"));
    assert!(output.contains("END"));
    assert_eq!(output.bytes().filter(|byte| *byte == b'x').count(), 100000);
    assert_eq!(
        std::fs::read_to_string(project_root.join("execution-count")).unwrap(),
        "a"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn message_text(message: &Message) -> String {
    message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => {
                    content.iter().find_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                }
                hull_core::ToolOutcome::Error { message, .. } => Some(message.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn idle_seat_wakes_once_with_the_failed_command_output() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, messages| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; echo 'suite failed'; exit 3"}),
                ),
                1 => text_turn("Waiting for the build"),
                _ => {
                    recorded
                        .lock()
                        .unwrap()
                        .push(messages.last().map(message_text).unwrap_or_default());
                    text_turn("Saw the failure")
                }
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;

    submit_project_shell_run(&runtime, project, seat, task, RunId::new())
        .await
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 2, "the seat is idle");
    std::fs::write(root.path().join("project/go"), "").unwrap();
    crate::eventually(Duration::from_secs(30), "the seat must wake", || {
        provider.request_count() == 3
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    {
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("suite failed") && seen[0].contains("\"exit_code\":3"));
    }
    assert_eq!(provider.request_count(), 3, "the wake arrives once");

    let restarted = scripted_runtime(root.path(), project, provider.clone()).await;
    assert!(
        restarted
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty(),
        "a delivered shell completion must not wake again after restart"
    );
    let runs = restarted
        .seat_transcript_runs(Some(project), seat)
        .await
        .unwrap();
    let activity = restarted
        .shell_activity(Some(project), runs[1].run)
        .await
        .unwrap();
    let results = activity.results;
    assert_eq!(runs[0].shell_completion_source, Some(runs[1].run));
    assert_eq!(runs[1].shell_completion_source, None);
    assert!(
        matches!(results.as_slice(), [result] if matches!(result.outcome(), hull_core::ToolOutcome::Error { message, .. } if message.contains("suite failed")))
    );
    assert_eq!(
        provider.request_count(),
        3,
        "restart does not redeliver completion"
    );
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn held_source_turn_persists_shell_result_but_never_resumes_after_interruption() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let gate = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"echo retained-result"}),
                ),
                _ => text_turn("This turn must not complete before interruption."),
            })
            .with_gate_at_call(1, gate.clone(), release.clone()),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;
    let handle = submit_project_shell_run(&runtime, project, seat, task, run).await;
    crate::eventually(
        Duration::from_secs(30),
        "the source turn must be held",
        || provider.request_count() == 2,
    )
    .await;
    crate::eventually(
        Duration::from_secs(30),
        "shell result must be durable before turn ends",
        || {
            let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
            database
                .query_row(
                    "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1",
                    [run.to_string()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .unwrap_or(None)
                .is_some_and(|context| context.contains("retained-result"))
        },
    )
    .await;
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );

    let activity = runtime.shell_activity(Some(project), run).await.unwrap();
    assert!(activity.running.is_empty());
    assert!(
        matches!(activity.results.as_slice(), [result] if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }))
    );
    runtime.cancel(run).await.unwrap();
    release.notify_waiters();
    assert!(
        handle.wait_for_completion().await.is_err(),
        "the deliberately interrupted source turn must not report success"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let resumed_provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not run")]));
    let reopened = scripted_runtime(root.path(), project, resumed_provider.clone()).await;
    assert!(
        reopened
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        resumed_provider.request_count(),
        0,
        "interrupted source never resumes itself"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}
impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn failed_saves(&self) -> usize {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .matches("shell completion wake could not be stored")
            .count()
    }
}

/// An idle seat whose command result could not be saved twice because SQLite stayed locked. The
/// returned connection still holds the writer lock, and the log is captured while its guard lives.
/// Needs a `current_thread` runtime.
async fn unsaved_shell_result() -> (
    tempfile::TempDir,
    Runtime,
    Arc<ScriptedProvider>,
    rusqlite::Connection,
    ProjectId,
    RunId,
    (Log, tracing::subscriber::DefaultGuard),
) {
    // No Runtime change reports the worker's failed completion write, so the test reads the log.
    // `set_default` is thread-local, hence the current_thread flavor.
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt().with_writer(log.clone()).finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell",
            "shell",
            json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; echo final-flush-result"}),
        ),
        text_turn("source finished"),
        text_turn("result read"),
    ]));
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;

    submit_project_shell_run(&runtime, project, seat, task, run)
        .await
        .wait_for_completion()
        .await
        .unwrap();
    crate::eventually(Duration::from_secs(10), "source turn must finish", || {
        provider.request_count() == 2
    })
    .await;
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::fs::write(root.path().join("project/go"), "").unwrap();
    crate::eventually(
        Duration::from_secs(30),
        "the completion write and its one retry must fail under the lock",
        || log.failed_saves() == 2,
    )
    .await;
    (
        root,
        runtime,
        provider,
        connection,
        project,
        run,
        (log, guard),
    )
}

/// Without a later turn or command to retry it, the scheduler's next scan saves the result.
#[tokio::test(flavor = "current_thread")]
async fn an_unsaved_shell_result_wakes_its_idle_seat_at_the_next_scheduler_scan() {
    let (_root, runtime, provider, connection, ..) = unsaved_shell_result().await;
    connection.execute_batch("COMMIT").unwrap();
    // Starting a running scheduler wakes it, as its clock resync does.
    runtime.start_routine_scheduler(None).unwrap();
    crate::eventually(
        Duration::from_secs(10),
        "the saved result must wake the seat",
        || provider.request_count() == 3 && !runtime.has_outstanding_work(),
    )
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A final shutdown must not tear down retained output when the durable completion write is still
/// blocked. Releasing the real SQLite writer lock lets the same Runtime retry its final flush.
#[tokio::test(flavor = "current_thread")]
async fn final_shell_completion_flush_can_retry_after_a_real_sqlite_lock() {
    let (root, runtime, _provider, connection, project, run, (log, _guard)) =
        unsaved_shell_result().await;
    // The scheduler, running since the command's turn ended, may be retrying the save as Hull
    // quits. Put it there: quitting waits for the locked database once, not once per writer.
    runtime.start_routine_scheduler(None).unwrap();
    tokio::task::yield_now().await;
    let first = tokio::time::timeout(
        Duration::from_secs(30),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .expect("the locked durable write must reach SQLite's bounded failure");
    assert!(
        matches!(
            first,
            Err(hull_runtime::RuntimeError::ShellCompletionPersistenceLost)
        ),
        "expected retained output to block shutdown, got {first:?}"
    );
    assert_eq!(log.failed_saves(), 3, "quitting waits for one refused save");
    assert!(
        connection
            .query_row(
                "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1",
                [run.to_string()],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap_or(None)
            .is_none(),
        "the locked write must not be mistaken for a durable wake"
    );

    connection.execute_batch("COMMIT").unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let wakes: i64 = database
        .query_row(
            "SELECT COUNT(*) FROM wake_intents WHERE source_run_id=?1 AND shell_task_id IS NOT NULL",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(wakes, 1, "retry must retain one durable completion wake");
    let context: String = database
        .query_row(
            "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1 AND shell_task_id IS NOT NULL",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(context.contains("final-flush-result"));
    drop(database);
    drop(runtime);

    let resumed_provider = Arc::new(ScriptedProvider::new(vec![text_turn("result read")]));
    let reopened = scripted_runtime(root.path(), project, resumed_provider).await;
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let stopped: Option<String> = database
        .query_row(
            "SELECT stop_reason FROM wake_intents WHERE source_run_id=?1 AND shell_task_id IS NOT NULL",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stopped, None, "restart must keep a saved shell result");
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn source_read_retires_a_durable_shell_wake_before_restart() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    // The turn's end also retires a wake it read, so look right after the read.
    let database_path = root.path().join("hull.sqlite");
    let after_read = Arc::new(Mutex::new(None::<String>));
    let recorded = after_read.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new()).with_responder(move |call, messages| match call {
            0 => tool_turn("start", "shell", json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"echo consume-before-restart"})),
            1 => tool_turn("wait", "shell", json!({"project_id":project,"action":"run","command":"sleep 1"})),
            2 => {
                let id = messages.iter().find_map(|message| serde_json::from_str::<Value>(&message_text(message)).ok()?.get("task_id")?.as_str().map(str::to_owned)).unwrap();
                tool_turn("read", "shell", json!({"project_id":project,"action":"read","task_id":id,"after_offset":0,"max_bytes":65536}))
            }
            _ => {
                *recorded.lock().unwrap() = rusqlite::Connection::open(&database_path)
                    .unwrap()
                    .query_row("SELECT stop_reason FROM wake_intents", [], |row| row.get(0))
                    .unwrap();
                text_turn("consumed")
            }
        }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;
    submit_project_shell_run(&runtime, project, seat, task, run)
        .await
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 4);
    assert!(
        after_read.lock().unwrap().is_some(),
        "source read must durably retire its wake"
    );
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let context: Option<String> = database
        .query_row(
            "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(context.is_some_and(|value| value.contains("consume-before-restart")));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened_provider = Arc::new(ScriptedProvider::new(vec![text_turn("must not replay")]));
    let reopened = scripted_runtime(root.path(), project, reopened_provider.clone()).await;
    assert!(
        reopened
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(reopened_provider.request_count(), 0);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn stopping_a_waking_command_cancels_its_wake() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, messages| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"exec /bin/sleep 30"}),
                ),
                1 => {
                    let started = messages.last().map(message_text).unwrap_or_default();
                    let id = serde_json::from_str::<Value>(&started).unwrap()["task_id"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    tool_turn(
                        "shell",
                        "shell",
                        json!({"project_id":project,"action":"cancel","task_id":id}),
                    )
                }
                _ => text_turn("Stopped it"),
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;

    submit_project_shell_run(&runtime, project, seat, task, RunId::new())
        .await
        .wait_for_completion()
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 3, "no wake turn follows the stop");
}

#[tokio::test]
async fn commands_that_exit_while_their_turn_runs_reach_its_next_step() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let seen = Arc::new(Mutex::new(String::new()));
    let recorded = seen.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, messages| match call {
                0..=2 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":format!("echo job-{call}")}),
                ),
                3 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"run","command":"sleep 1"}),
                ),
                _ => {
                    *recorded.lock().unwrap() =
                        messages.iter().filter(|message| hull_runtime::is_command_result(message)).map(message_text).collect::<Vec<_>>().join("\n");
                    text_turn("Saw them")
                }
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;

    submit_project_shell_run(&runtime, project, seat, task, RunId::new())
        .await
        .wait_for_completion()
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.matches("Background command finished").count(),
        3,
        "{seen}"
    );
    assert!(
        seen.contains("echo job-0")
            && seen.contains("echo job-2")
            && seen.contains("bytes of output")
    );
    assert_eq!(provider.request_count(), 5, "no wake turn follows");
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let live: i64 = database
        .query_row(
            "SELECT COUNT(*) FROM wake_intents WHERE state='pending' AND stop_reason IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(live, 0, "nothing is left to wake the seat after a restart");
}

#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "Asserting that no wake arrives needs a bounded wait for one that would."
)]
async fn a_stopped_seat_is_not_woken_by_commands_that_exit_later() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; touch exited"}),
                ),
                1 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","command":"echo $$ > server; exec /bin/sleep 30"}),
                ),
                2 => {
                    tool_turn(
                        "shell",
                        "shell",
                        json!({"project_id":project,"action":"run","command":"sleep 30"}),
                    )
                }
                _ => text_turn("never reached"),
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;

    let run = RunId::new();
    let handle = submit_project_shell_run(&runtime, project, seat, task, run).await;
    crate::eventually(
        Duration::from_secs(30),
        "the seat must be running sleep",
        || provider.request_count() == 3,
    )
    .await;
    runtime.cancel(run).await.unwrap();
    drop(handle.wait_for_completion().await);
    std::fs::write(root.path().join("project/go"), "").unwrap();
    crate::eventually(Duration::from_secs(30), "the command must exit", || {
        root.path().join("project/exited").exists()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The server outlives the stopped turn and stopping the idle seat's work, and is not
    // unfinished work: only stopping it ends it.
    runtime.stop_seat(project, seat).await.unwrap();
    let server = std::fs::read_to_string(root.path().join("project/server")).unwrap();
    let alive = || {
        std::process::Command::new("/bin/kill")
            .args(["-0", server.trim()])
            .status()
            .unwrap()
            .success()
    };
    assert!(alive(), "the server must still be up");
    assert_eq!(runtime.background_run(Some(project), seat), Some(run));
    assert!(runtime.has_running_commands() && !runtime.has_outstanding_work());
    runtime
        .stop_background_commands(Some(project), seat)
        .await
        .unwrap();
    assert!(!alive(), "stopping the commands must end the server");
    assert!(!runtime.has_running_commands());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 3, "no wake follows the stop");
}

/// A login shell that failed at startup is captured again by the next thing that needs it, once
/// for everyone waiting, and a command that could not start says why.
#[tokio::test]
async fn a_failed_login_shell_capture_heals_on_the_next_demand() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let shell = root.path().join("login-shell");
    std::fs::write(
        &shell,
        "#!/bin/sh\necho x >> \"$HOME/attempts\"\n[ -f \"$HOME/repaired\" ] || exit 1\nshift 3\nexec /bin/sh -c \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    let attempts = {
        let log = root.path().join("attempts");
        move || std::fs::read_to_string(&log).map_or(0, |log| log.lines().count())
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (recorded, repaired) = (seen.clone(), root.path().join("repaired"));
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call, messages| {
            recorded
                .lock()
                .unwrap()
                .push(messages.last().map(message_text).unwrap_or_default());
            if call == 1 {
                std::fs::write(&repaired, "").unwrap();
            }
            match call {
                0 | 1 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"command":"echo healed"}),
                ),
                _ => text_turn("Done"),
            }
        },
    ));
    let environment = hull_runtime::ShellEnvironmentState::login_shell(
        shell,
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    );
    let runtime = scripted_runtime_with(root.path(), project, provider.clone(), environment).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;
    let cancellation = tokio_util::sync::CancellationToken::new();

    let (first, second) = tokio::join!(
        runtime.shell_environment(&cancellation),
        runtime.shell_environment(&cancellation)
    );
    assert!(first.is_err() && second.is_err());
    assert_eq!(
        attempts(),
        1,
        "callers share one capture and nothing retries it"
    );

    submit_project_shell_run(&runtime, project, seat, task, RunId::new())
        .await
        .wait_for_completion()
        .await
        .unwrap();
    let seen = seen.lock().unwrap().clone();
    assert!(
        seen[1].contains("No process was started")
            && seen[1].contains("shell exited unsuccessfully"),
        "{}",
        seen[1]
    );
    assert!(seen[2].contains("healed"), "{}", seen[2]);
    assert_eq!(attempts(), 3);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn hull_chat_timer_wakes_it_after_the_turn_ends() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seen = Arc::new(Mutex::new(String::new()));
    let recorded = seen.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, messages| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"sleep 1"}),
                ),
                1 => text_turn("I'll check back when the timer ends"),
                _ => {
                    *recorded.lock().unwrap() = messages.last().map(message_text).unwrap_or_default();
                    text_turn("Timer done")
                }
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();

    runtime
        .send_to_seat(shell_message(&runtime, RunId::new()))
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(provider.request_count(), 2, "Hull chat is idle");
    crate::eventually(Duration::from_secs(30), "Hull chat must wake", || {
        provider.request_count() == 3
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let seen = seen.lock().unwrap();
    assert!(
        seen.contains("status completed") && seen.contains("exit code 0"),
        "{seen}"
    );
    assert_eq!(provider.request_count(), 3, "the wake arrives once");
}

#[tokio::test]
async fn hull_chat_shell_runs_in_home_without_a_project_and_in_the_target_project() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "no-project",
            "shell",
            json!({"action":"run","command":"pwd"}),
        ),
        tool_turn(
            "targeted",
            "shell",
            json!({"project_id":project,"action":"run","command":"pwd"}),
        ),
        text_turn("Done"),
    ]));
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime.pin_project_roots().await.unwrap();
    crate::tell_seat(
        &runtime,
        runtime.hull_seat_id(),
        RunId::new(),
        "Where am I?",
    )
    .await;
    let results = provider.requests(|requests| {
        let mut results = Vec::new();
        for block in requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
        {
            if let ContentBlock::ToolResult(result) = block {
                results.push(format!("{:?}", result.outcome()));
            }
        }
        results
    });
    let home = std::env::home_dir().unwrap();
    assert!(
        results[0].contains(home.to_str().unwrap()),
        "{}",
        results[0]
    );
    assert!(results[1].contains("project"), "{}", results[1]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A finished or stopped command releases its seat even when a child ignores SIGTERM or leaves the
/// process group holding the output pipes. Waiting messages then arrive once each, in order.
#[tokio::test]
async fn leftover_preview_child_releases_the_seat_and_its_queued_messages() {
    tokio::join!(
        leftover_child("(trap '' TERM; exec /bin/sleep 300)", false, true),
        leftover_child("(trap '' TERM; exec /bin/sleep 300)", true, true),
        leftover_child("set -m; /bin/sleep 300", false, false),
    );
}

async fn leftover_child(child: &str, cancel: bool, in_group: bool) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let command = format!(
        "printf x >> runs; printf saved > preview.html; {child} & echo $! > child; while [ ! -f exit ]; do sleep 0.05; done"
    );
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new()).with_responder(move |call, _| match call {
            0 => tool_turn(
                "shell",
                "shell",
                json!({"project_id":project,"action":"run","command":command}),
            ),
            _ => text_turn("done"),
        }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    create_project_shell_seat(&runtime, project, seat, task).await;
    let delivery = submit_project_shell_run(&runtime, project, seat, task, run).await;
    let files = root.path().join("project");
    let mut pid = String::new();
    crate::eventually(Duration::from_secs(30), "the child should start", || {
        pid = std::fs::read_to_string(files.join("child")).unwrap_or_default();
        pid.ends_with('\n')
    })
    .await;

    let sent = ["follow-up one", "follow-up two", "follow-up three"];
    let mut followups = Vec::new();
    for text in sent {
        let mut input = project_shell_message(seat, project, task, RunId::new());
        input.message = Message::from_text(Role::User, text);
        followups.push(runtime.send_to_seat(input).await.unwrap());
    }
    if cancel {
        runtime.cancel(run).await.unwrap();
    } else {
        std::fs::write(files.join("exit"), "").unwrap();
    }
    tokio::time::timeout(Duration::from_secs(60), async {
        assert_eq!(delivery.wait_for_completion().await.is_err(), cancel);
        for followup in followups {
            followup.wait_for_completion().await.unwrap();
        }
    })
    .await
    .expect("a leftover child must not hold the seat");

    if !cancel {
        let page = match last_tool_outcome(&runtime, Some(project), run).await {
            hull_core::ToolOutcome::Success { content } if in_group => {
                let [ContentBlock::Text { text }] = content.as_slice() else {
                    panic!("a shell result is one text block");
                };
                text.clone()
            }
            hull_core::ToolOutcome::Error { code, message } if !in_group => {
                assert_eq!(code, "outcome_unknown");
                message
            }
            outcome => panic!("unexpected leftover child outcome: {outcome:?}"),
        };
        let page = tool_result(&Value::String(page)).unwrap();
        assert_eq!(page["exit_code"], 0);
    }
    let alive = std::process::Command::new("/bin/kill")
        .args(["-9", pid.trim()])
        .output()
        .unwrap()
        .status
        .success();
    assert_eq!(alive, !in_group);
    assert_eq!(std::fs::read_to_string(files.join("runs")).unwrap(), "x");
    assert_eq!(
        std::fs::read_to_string(files.join("preview.html")).unwrap(),
        "saved"
    );
    provider.requests(|requests| {
        let received: Vec<_> = requests[if cancel { 1 } else { 2 }..]
            .iter()
            .map(|request| {
                let last = request
                    .messages
                    .iter()
                    .rfind(|message| message.role() == Role::User)
                    .unwrap();
                format!("{:?}", last.content())
            })
            .collect();
        assert_eq!(received.len(), sent.len());
        for (received, sent) in received.iter().zip(sent) {
            assert!(received.contains(sent), "{received}");
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_message_or_two_minutes_moves_a_foreground_command_to_the_background() {
    for (stop, message) in [(false, true), (true, true), (false, false)] {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let (seat, task) = (SeatId::new(), TaskId::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let (gate, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let provider = Arc::new(
            ScriptedProvider::new(Vec::new())
                .with_responder(move |call, messages| {
                    if call == 0 {
                        return tool_turn(
                            "shell",
                            "shell",
                            json!({"project_id":project,"command":"echo $$ > pid; echo early; while [ ! -f go ]; do sleep 0.02; done; echo late"}),
                        );
                    }
                    recorded
                        .lock()
                        .unwrap()
                        .push(messages.iter().rev().take(2).map(message_text).collect::<String>());
                    text_turn("Noted")
                })
                .with_gate_at_call(1, gate.clone(), release.clone()),
        );
        let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
        runtime
            .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
                configured_routes: vec![RouteId::from("scripted")],
                ..hull_runtime::HostProviderRouteSettings::default()
            })
            .unwrap();
        create_project_shell_seat(&runtime, project, seat, task).await;
        let run = RunId::new();
        let handle = submit_project_shell_run(&runtime, project, seat, task, run).await;
        let pid_file = root.path().join("project/pid");
        crate::eventually(Duration::from_secs(30), "the command must start", || {
            std::fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n'))
        })
        .await;

        if message {
            let mut correction = project_shell_message(seat, project, task, RunId::new());
            correction.message = Message::from_text(Role::User, "also check the logs");
            let queued = correction.execution.run;
            let _correction = runtime.send_to_seat(correction).await.unwrap();
            assert!(runtime.steer_queued_seat_message(queued).await.unwrap());
        } else {
            crate::code_mode_cancel::skip(Duration::from_secs(120)).await;
        }
        tokio::time::timeout(Duration::from_secs(30), gate.notified())
            .await
            .expect("the seat works on while the command runs");

        let activity = runtime.shell_activity(Some(project), run).await.unwrap();
        assert_eq!(activity.running.len(), 1);
        assert!(activity.results.is_empty());
        if stop {
            runtime.cancel(run).await.unwrap();
            // It keeps running, and its call still shows that, though nothing waits for it.
            let activity = runtime.shell_activity(Some(project), run).await.unwrap();
            assert_eq!(activity.running.len(), 1);
            assert!(!runtime.has_outstanding_work() && runtime.has_running_commands());
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            let alive = std::process::Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap();
            assert!(!alive.status.success(), "quitting stops the command");
            assert_eq!(
                provider.request_count(),
                2,
                "a stopped command wakes nobody"
            );
            continue;
        }
        release.notify_one();
        handle.wait_for_completion().await.unwrap();
        // A one-shot prompt waits for the turn that reads the result.
        let cancellation = tokio_util::sync::CancellationToken::new();
        let (runs, ()) = tokio::join!(
            runtime.wait_for_task_reply(project, run, &cancellation),
            async { std::fs::write(root.path().join("project/go"), "").unwrap() }
        );
        assert_eq!(runs.unwrap().len(), 2);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let seen = seen.lock().unwrap();
        assert!(
            seen[0].contains("also check the logs") == message
                && seen[0].contains("ran for two minutes") != message
                && seen[0].contains("early")
                && seen[0].contains("moved to the background"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("status completed"), "{}", seen[1]);
        assert_eq!(provider.request_count(), 3, "the command reports once");
    }
}

/// A finished command's saved result is still work until its seat has answered it, so nothing
/// that waits for Hull to finish may exit or restart in between.
#[tokio::test(flavor = "current_thread")]
async fn a_finished_command_is_outstanding_until_its_seat_has_answered() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let go = root.path().join("project/go");
    let command = "while [ ! -f go ]; do sleep 0.05; done; rm go";
    let start = || {
        tool_turn(
            "start",
            "shell",
            json!({"project_id":project,"action":"start","wake_on_exit":true,"command":command}),
        )
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        start(),
        text_turn("Waiting"),
        text_turn("It finished"),
        start(),
        text_turn("Waiting"),
        text_turn("It finished"),
    ]));
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    let (worker, task) = (SeatId::new(), TaskId::new());
    create_project_shell_seat(&runtime, project, worker, task).await;
    let lead = runtime.ensure_default_project_lead(project).await.unwrap();
    let (lead, lead_task) = (lead.designation.seat.unwrap(), TaskId::new());
    runtime
        .create_task_with_input(
            project,
            lead_task,
            "Lead's shell task".into(),
            lead,
            vec![Message::from_text(Role::User, "Check shell output access")],
        )
        .await
        .unwrap();

    // A seat, then the project lead.
    for (seat, task, asked) in [(worker, task, 3), (lead, lead_task, 6)] {
        runtime
            .send_to_seat(project_shell_message(seat, project, task, RunId::new()))
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
        let mut changes = runtime.subscribe_changes();
        std::fs::write(&go, "").unwrap();

        // What a restart for an update or an idle `hull run` waits for.
        tokio::time::timeout(Duration::from_secs(30), async {
            while runtime.has_outstanding_work() {
                changes.recv().await.unwrap();
            }
        })
        .await
        .expect("Hull must settle after the reply");
        assert_eq!(
            provider.request_count(),
            asked,
            "Hull looked finished before the result was answered"
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
