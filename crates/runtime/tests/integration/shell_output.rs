use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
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

fn shell_script<'a>(unix: &'a str, windows: &'a str) -> &'a str {
    if cfg!(windows) { windows } else { unix }
}

async fn scripted_runtime(
    root: &std::path::Path,
    project: ProjectId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let project_root = root.join("project");
    std::fs::create_dir(&project_root).unwrap();
    let provider_id = ProviderId::from("scripted");
    let environment = crate::fixture_shell_environment(root).await;
    let runtime = Runtime::open_with_tools(
        root,
        vec![Route::new(
            RouteId::from("scripted"),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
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
                    json!({"project_id":project,"action":"start","command":shell_script("printf owner-output", "[Console]::Write('owner-output')")}),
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
        .create_task(project, task, "Shell task".into(), seat)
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
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Check shell output access".into(),
            }],
        ),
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
                let script = shell_script(
                    "printf a >> execution-count; printf 'START🦀'; head -c 100000 /dev/zero | tr '\\0' x; printf END",
                    "[IO.File]::AppendAllText([IO.Path]::Combine([Environment]::CurrentDirectory,'execution-count'),'a'); [Console]::Write('START🦀' + ('x' * 100000) + 'END')",
                );
                json!({"project_id":project,"action":action,"command":format!("{script}{suffix}")})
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
                    if !completed {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    0
                };
                let max_bytes = if completed { 65536 } else { 1 };
                json!({"project_id":project,"action":"read","task_id":task_id,"after_offset":after_offset,"max_bytes":max_bytes})
            };
            response(&mut socket, &tool_call(index, &arguments));
        }
        output
    })
}

#[cfg(unix)]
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
    let script = shell_script(
        "printf '%s' $$ > child-pid; printf x >> execution-count; exec /bin/sleep 30",
        "[IO.File]::WriteAllText((Join-Path $PWD 'child-pid'),[string]$PID); [IO.File]::AppendAllText((Join-Path $PWD 'execution-count'),'x'); Start-Sleep -Seconds 30",
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell",
            "shell",
            json!({"project_id":project,"action":"run","command":script}),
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
    let ready = crate::eventually_result(Duration::from_secs(90), || {
        std::fs::read_to_string(&marker).is_ok_and(|value| value == "x")
    })
    .await;
    if !ready {
        let transcript = runtime
            .transcript_page(None, run, None, 100, 1_048_576)
            .await;
        panic!(
            "shell must finish its first write; marker={:?}; child_pid={:?}; requests={}; transcript={transcript:?}",
            std::fs::read_to_string(&marker),
            std::fs::read_to_string(root.path().join("project/child-pid")),
            provider.request_count(),
        );
    }
    let pid = std::fs::read_to_string(root.path().join("project/child-pid")).unwrap();
    #[cfg(windows)]
    let child = crate::open_fixture_process(pid.trim().parse().unwrap());
    tokio::time::timeout(Duration::from_secs(30), async {
        let (first, second) = tokio::join!(runtime.cancel(run), runtime.cancel(run));
        first.unwrap();
        second.unwrap();
    })
    .await
    .expect("concurrent cancellation must finish");
    assert!(delivery.wait_for_completion().await.is_err());
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "x");
    #[cfg(windows)]
    assert!(crate::fixture_process_has_exited(&child));
    #[cfg(unix)]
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
    let runtime = scripted_runtime(root.path(), project, provider).await;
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

#[cfg(unix)]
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
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Run shell".into(),
            }],
        ),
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
    let environment = crate::fixture_shell_environment(root.path()).await;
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
    assert_eq!(
        output.bytes().filter(|byte| *byte == b'x').count(),
        100000,
        "non-payload output: {:?}",
        output
            .chars()
            .filter(|&character| character != 'x')
            .take(200)
            .collect::<String>()
    );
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
    let script = shell_script(
        "while [ ! -f go ]; do sleep 0.02; done; echo 'suite failed'; exit 3",
        "while (!(Test-Path -LiteralPath 'go')) { Start-Sleep -Milliseconds 20 }; [Console]::WriteLine('suite failed'); exit 3",
    );
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_input_tokens(1)
            .with_responder(move |call, messages| match call {
                0 => tool_turn(
                    "shell",
                    "shell",
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":script}),
                ),
                1 => text_turn("Waiting for the build"),
                2 => {
                    let notice = messages.last().expect("the wake includes its completion notice");
                    assert_eq!(notice.display_text(), Some("Shell notification · Background command exited with code 3"));
                    let wake = message_text(notice);
                    let id = wake
                        .split_once("shell command ")
                        .and_then(|(_, rest)| rest.split_whitespace().next())
                        .unwrap_or_default()
                        .to_owned();
                    recorded.lock().unwrap().push(wake);
                    tool_turn(
                        "shell",
                        "shell",
                        json!({"project_id":project,"action":"read","task_id":id}),
                    )
                }
                _ => {
                    let output = messages
                        .iter()
                        .rev()
                        .find(|message| message.role() == Role::Tool)
                        .map(message_text)
                        .unwrap_or_default();
                    recorded.lock().unwrap().push(output);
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
    crate::eventually(Duration::from_secs(90), "the seat must wake", || {
        provider.request_count() == 4
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let seen = seen.lock().unwrap();
    assert!(seen[0].contains("status failed") && seen[0].contains("exit code 3"));
    assert!(seen[1].contains("suite failed") && seen[1].contains("\"exit_code\":3"));
    assert_eq!(provider.request_count(), 4, "the wake arrives once");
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
                    json!({"project_id":project,"action":"start","wake_on_exit":true,"command":shell_script("exec /bin/sleep 30", "Start-Sleep -Seconds 30")}),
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
    crate::eventually(Duration::from_secs(90), "Hull chat must wake", || {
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
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Where am I?".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("scripted"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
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
                let hull_core::ToolOutcome::Success { content } = result.outcome() else {
                    panic!("shell command failed: {:?}", result.outcome());
                };
                let output = content
                    .iter()
                    .find_map(|block| match block {
                        ContentBlock::Text { text } => serde_json::from_str::<Value>(text)
                            .ok()
                            .and_then(|page| page["output"].as_str().map(str::to_owned)),
                        _ => None,
                    })
                    .expect("shell command returned an output page");
                results.push(output);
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
