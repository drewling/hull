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
    let project_root = root.join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let (routes, providers) =
        crate::scripted_registry("scripted", "scripted", "scripted", provider);
    let runtime = Runtime::open_with_tools(
        root,
        routes,
        providers,
        vec![ToolRegistration::project_shell(project)],
        Some(environment),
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
            .with_input_tokens(1)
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
        seat,
        message: Message::from_text(Role::User, "Check shell output access"),
        execution: SeatMessageExecution {
            run,
            work: Some((Scope::of_project(project), task)),
            route: RouteId::from("scripted"),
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
        .send_to_seat_with_cancellation(
            project_shell_message(seat, project, task, run),
            tokio_util::sync::CancellationToken::new(),
        )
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

fn assert_first_page(request: &Value, result: &Value, fail: bool) {
    assert_eq!(result["status"], if fail { "failed" } else { "completed" });
    assert_eq!(result["has_more"], true);
    if fail {
        assert_eq!(result["exit_code"], 2);
        let last = last_tool_text(request);
        assert!(last.contains("unsuccessfully") && last.contains("Retained output page: "));
    }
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
                    assert_first_page(&request, &result, fail);
                    task_id = result["task_id"].as_str().unwrap().to_owned();
                    output.push_str(result["output"].as_str().unwrap());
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
        .send_to_seat_with_cancellation(
            shell_message(&runtime, run, "scripted"),
            tokio_util::sync::CancellationToken::new(),
        )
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
        .send_to_seat_with_cancellation(
            shell_message(&runtime, run, "scripted"),
            tokio_util::sync::CancellationToken::new(),
        )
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

fn shell_message(runtime: &Runtime, run: RunId, route: &str) -> DeliverSeatMessageInput {
    DeliverSeatMessageInput {
        seat: runtime.hull_seat_id(),
        message: Message::from_text(Role::User, "Run shell"),
        execution: SeatMessageExecution {
            run,
            work: None,
            route: RouteId::from(route),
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
        .send_to_seat_with_cancellation(
            shell_message(&runtime, run, "local"),
            tokio_util::sync::CancellationToken::new(),
        )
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
            .with_input_tokens(1)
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
            default_route: Some(RouteId::from("scripted")),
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
            .with_input_tokens(1)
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
            default_route: Some(RouteId::from("scripted")),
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

#[tokio::test]
async fn shell_completion_retries_a_real_sqlite_lock_while_source_turn_is_held() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let gate = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_input_tokens(1)
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; echo retry-result"}),
                ),
                _ => text_turn("held"),
            })
            .with_gate_at_call(1, gate.clone(), release.clone()),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted")),
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    create_project_shell_seat(&runtime, project, seat, task).await;
    let handle = submit_project_shell_run(&runtime, project, seat, task, run).await;
    crate::eventually(Duration::from_secs(30), "source turn is held", || {
        provider.request_count() == 2
    })
    .await;
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::fs::write(root.path().join("project/go"), "").unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    connection.execute_batch("COMMIT").unwrap();
    crate::eventually(
        Duration::from_secs(30),
        "completion retries after database lock",
        || {
            let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
            database
                .query_row(
                    "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1",
                    [run.to_string()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .unwrap_or(None)
                .is_some_and(|context| context.contains("retry-result"))
        },
    )
    .await;
    runtime.cancel(run).await.unwrap();
    release.notify_waiters();
    assert!(handle.wait_for_completion().await.is_err());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A final shutdown must not tear down retained output when the durable completion write is still
/// blocked. Releasing the real SQLite writer lock lets the same Runtime retry its final flush.
#[tokio::test]
async fn final_shell_completion_flush_can_retry_after_a_real_sqlite_lock() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "shell",
                "shell",
                json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; echo final-flush-result; touch shell-exited"}),
            ),
            text_turn("source finished"),
        ])
        .with_input_tokens(1),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted")),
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
    crate::eventually(Duration::from_secs(10), "shell worker must exit", || {
        root.path().join("project/shell-exited").exists()
    })
    .await;
    // Whether the worker has already claimed the write or final shutdown performs the first
    // durable attempt, the lock must make shutdown fail without destroying retained output.
    // This waits for SQLite's bounded busy failure instead of guessing when Tokio schedules the
    // worker after process exit.
    let first = tokio::time::timeout(
        Duration::from_secs(10),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .expect("the locked durable write must reach SQLite's bounded failure");
    assert!(matches!(
        first,
        Err(hull_runtime::RuntimeError::ShellCompletionPersistenceLost)
    ));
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
    crate::eventually(
        Duration::from_secs(15),
        "the in-flight write must finish",
        || {
            let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
            database
                .query_row(
                    "SELECT continuation_context FROM wake_intents WHERE source_run_id=?1",
                    [run.to_string()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .unwrap_or(None)
                .is_some_and(|context| context.contains("final-flush-result"))
        },
    )
    .await;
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
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new()).with_responder(move |call, messages| match call {
            0 => tool_turn("start", "shell", json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"echo consume-before-restart"})),
            1 => tool_turn("wait", "shell", json!({"project_id":project,"action":"run","command":"sleep 1"})),
            2 => {
                let id = messages.iter().find_map(|message| serde_json::from_str::<Value>(&message_text(message)).ok()?.get("task_id")?.as_str().map(str::to_owned)).unwrap();
                tool_turn("read", "shell", json!({"project_id":project,"action":"read","task_id":id,"after_offset":0,"max_bytes":65536}))
            }
            _ => text_turn("consumed"),
        }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted")),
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
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let (context, stopped): (Option<String>, Option<String>) = database
        .query_row(
            "SELECT continuation_context,stop_reason FROM wake_intents WHERE source_run_id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(context.is_some_and(|value| value.contains("consume-before-restart")));
    assert!(
        stopped.is_some(),
        "source read must durably retire its wake"
    );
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
            .with_input_tokens(1)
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
            default_route: Some(RouteId::from("scripted")),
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
async fn commands_that_exit_while_the_seat_is_busy_wake_it_once_with_their_commands() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let seen = Arc::new(Mutex::new(String::new()));
    let recorded = seen.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_input_tokens(1)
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
                4 => text_turn("Waiting for the jobs"),
                _ => {
                    *recorded.lock().unwrap() = messages.last().map(message_text).unwrap_or_default();
                    text_turn("Saw them")
                }
            }),
    );
    let runtime = scripted_runtime(root.path(), project, provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted")),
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
    crate::eventually(Duration::from_secs(30), "the seat must wake", || {
        provider.request_count() == 6
    })
    .await;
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
    assert_eq!(provider.request_count(), 6, "one wake for all three");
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
            .with_input_tokens(1)
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done; touch exited"}),
                ),
                1 => {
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
            default_route: Some(RouteId::from("scripted")),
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
        || provider.request_count() == 2,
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 2, "no wake follows the stop");
}

#[tokio::test]
async fn hull_chat_timer_wakes_it_after_the_turn_ends() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seen = Arc::new(Mutex::new(String::new()));
    let recorded = seen.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_input_tokens(1)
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
            default_route: Some(RouteId::from("scripted")),
            configured_routes: vec![RouteId::from("scripted")],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();

    runtime
        .send_to_seat_with_cancellation(
            shell_message(&runtime, RunId::new(), "scripted"),
            tokio_util::sync::CancellationToken::new(),
        )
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
        "scripted",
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

async fn leftover_child(child: &str, cancel: bool, cleaned: bool) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let command = format!(
        "printf x >> runs; printf saved > preview.html; {child} & echo $! > child; while [ ! -f exit ]; do sleep 0.05; done"
    );
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_input_tokens(1)
            .with_responder(move |call, _| match call {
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
        followups.push(
            runtime
                .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
                .await
                .unwrap(),
        );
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
        let hull_core::ToolOutcome::Error { code, message } =
            last_tool_outcome(&runtime, Some(project), run).await
        else {
            panic!("a leftover child leaves the outcome uncertain");
        };
        assert_eq!(code, "outcome_unknown");
        let page = tool_result(&Value::String(message)).unwrap();
        assert_eq!(page["exit_code"], 0);
        assert_eq!(page["cleanup_complete"], cleaned);
    }
    let alive = std::process::Command::new("/bin/kill")
        .args(["-9", pid.trim()])
        .output()
        .unwrap()
        .status
        .success();
    assert_eq!(alive, !cleaned);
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
async fn a_message_moves_a_foreground_command_to_the_background() {
    for stop in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let (seat, task) = (SeatId::new(), TaskId::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let (gate, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let provider = Arc::new(
            ScriptedProvider::new(Vec::new())
                .with_input_tokens(1)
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
                default_route: Some(RouteId::from("scripted")),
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

        let mut correction = project_shell_message(seat, project, task, RunId::new());
        correction.message = Message::from_text(Role::User, "also check the logs");
        let queued = correction.execution.run;
        let _correction = runtime
            .send_to_seat_with_cancellation(correction, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        assert!(runtime.steer_queued_seat_message(queued).unwrap());
        tokio::time::timeout(Duration::from_secs(30), gate.notified())
            .await
            .expect("the seat reads the message while the command runs");

        if stop {
            runtime.cancel(run).await.unwrap();
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            let alive = std::process::Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap();
            assert!(
                !alive.status.success(),
                "stopping the run stops the command"
            );
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            assert_eq!(
                provider.request_count(),
                2,
                "a stopped command wakes nobody"
            );
            continue;
        }
        release.notify_one();
        handle.wait_for_completion().await.unwrap();
        std::fs::write(root.path().join("project/go"), "").unwrap();
        crate::eventually(Duration::from_secs(30), "the seat must wake", || {
            provider.request_count() == 3
        })
        .await;
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let seen = seen.lock().unwrap();
        assert!(
            seen[0].contains("also check the logs")
                && seen[0].contains("early")
                && seen[0].contains("moved to the background"),
            "{}",
            seen[0]
        );
        assert!(seen[1].contains("status completed"), "{}", seen[1]);
        assert_eq!(provider.request_count(), 3, "the command reports once");
    }
}
