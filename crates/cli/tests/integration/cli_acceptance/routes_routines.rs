use super::*;
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineRevision, Scope,
    SeatModelRoute, Timestamp,
};
use std::{io::Write as _, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

const API_KEY_ENV: &str = "HULL_QA_LOCAL_PROVIDER_KEY";

struct LocalProvider {
    endpoint: String,
    requests: mpsc::UnboundedReceiver<serde_json::Value>,
}

async fn local_provider() -> LocalProvider {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sender, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let sender = sender.clone();
            tokio::spawn(async move {
                let mut headers = Vec::new();
                let mut byte = [0_u8; 1];
                while !headers.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    headers.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&headers);
                let size = text
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let mut body = vec![0; size];
                if stream.read_exact(&mut body).await.is_err() {
                    return;
                }
                let Ok(request) = serde_json::from_slice::<serde_json::Value>(&body) else {
                    return;
                };
                if sender.send(request).is_err() {
                    return;
                }
                let response = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"verified\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                stream
                    .write_all(reply.as_bytes())
                    .await
                    .expect("send local provider response");
            });
        }
    });
    LocalProvider { endpoint, requests }
}

fn write_routes(data: &Path, default: Option<&str>, endpoint: &str) {
    let routes = [("route-a", "model-a"), ("route-b", "model-b")]
        .into_iter()
        .map(|(id, model)| {
            serde_json::json!({
                "id": id, "provider_id": id, "provider": "chat_completions",
                "endpoint": endpoint, "api_key_env": API_KEY_ENV, "model": model
            })
        })
        .collect::<Vec<_>>();
    fs::write(
        data.join("provider-routes.json"),
        serde_json::json!({
            "default_route": default, "routes": routes
        })
        .to_string(),
    )
    .unwrap();
}

fn hull_command(data: &Path, home: &Path) -> Command {
    // Debug binaries load allowlisted credentials from the repository .env file.
    let repository = data.parent().unwrap().join("empty-hull-repository");
    fs::create_dir_all(repository.join("crates/runtime")).unwrap();
    fs::write(repository.join("Cargo.toml"), "[workspace]\n").unwrap();
    fs::write(repository.join("crates/runtime/Cargo.toml"), "[package]\n").unwrap();
    assert!(!repository.join(".env").exists());
    let mut command = Command::new(env!("CARGO_BIN_EXE_hull"));
    command
        .env("HOME", home)
        .env("SHELL", "/bin/sh")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HULL_DATA_DIR", data)
        .env("HULL_REPO_ROOT", repository)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost");
    for variable in [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "OPENROUTER_API_KEY",
        "GROQ_API_KEY",
        "DEEPSEEK_API_KEY",
        "TOGETHER_API_KEY",
        "GEMINI_API_KEY",
        "EXA_API_KEY",
        "TAVILY_API_KEY",
        "RUST_LOG",
        "HULL_KEYCHAIN_SERVICE_SUFFIX",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        command.env_remove(variable);
    }
    command.env(API_KEY_ENV, "local-test-only");
    command
}

fn cli_command(data: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    hull_command(data, home).args(args).output().unwrap()
}

// In-process setup/readback avoids the test runner shell; spawned CLI commands still exercise
// shell capture.
fn open_test_runtime(data: &Path) -> Runtime {
    Runtime::new(
        Store::open(data.join("hull.sqlite")).unwrap(),
        data.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap()
}

fn pin_route_b_then_change_default(
    data: &Path,
    home: &Path,
    seat: SeatId,
    provider: &LocalProvider,
) {
    write_routes(data, Some("route-b"), &provider.endpoint);
    let seat_id = seat.to_string();
    let selected = cli_command(data, home, &["seat", &seat_id, "send", "/model route-b"]);
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    write_routes(data, Some("route-a"), &provider.endpoint);
}

async fn seed_workspace(data: &Path, home: &Path, root: &Path) -> (ProjectId, SeatId) {
    fs::create_dir_all(data).unwrap();
    fs::create_dir_all(home).unwrap();
    fs::create_dir_all(root).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    fs::write(data.join("project-id"), project.as_uuid().to_string()).unwrap();
    let runtime = open_test_runtime(data);
    runtime
        .create_project(project, "CLI acceptance".into(), root.to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (project, seat)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_cli_route_survives_default_change_and_process_restart() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    pin_route_b_then_change_default(&data, &home, seat, &provider);
    let seat_id = seat.to_string();
    let output = cli_command(
        &data,
        &home,
        &["seat", &seat_id, "send", "Use the saved route"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request["model"], "model-b");
    let (runtime, reopened_project) = cli::open_runtime(&data).await.unwrap();
    assert_eq!(reopened_project, project);
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .current,
        Some(SeatModelRoute::new("route-b").unwrap())
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_create_uses_the_saved_route_and_does_not_fall_back_if_it_disappears() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    pin_route_b_then_change_default(&data, &home, seat, &provider);
    let project_id = project.to_string();
    let seat_id = seat.to_string();
    let arguments = [
        "work",
        "create",
        "--project",
        &project_id,
        "--seat",
        &seat_id,
        "Continue with the selected route",
        "--json",
    ];
    let output = cli_command(&data, &home, &arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(created["status"], "completed");
    assert_eq!(created["run_status"], "completed");
    let task = created["task"].as_str().unwrap();
    let status = cli_command(
        &data,
        &home,
        &["work", "status", task, "--project", &project_id, "--json"],
    );
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["run"], created["run"]);
    assert_eq!(status["run_status"], "completed");
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request["model"], "model-b");

    fs::write(
        data.join("provider-routes.json"),
        serde_json::json!({
            "default_route": "route-a",
            "routes": [{
                "id": "route-a", "provider_id": "route-a", "provider": "chat_completions",
                "endpoint": provider.endpoint.clone(), "api_key_env": API_KEY_ENV, "model": "model-a"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let queued = cli_command(&data, &home, &arguments);
    assert!(
        queued.status.success(),
        "{}",
        String::from_utf8_lossy(&queued.stderr)
    );
    let queued: serde_json::Value = serde_json::from_slice(&queued.stdout).unwrap();
    assert_eq!(queued["status"], "queued");
    assert_eq!(
        queued["start_reason"],
        "the selected seat route is unavailable; work remains queued without host-default fallback"
    );
    assert!(matches!(
        provider.requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

fn assert_pipe_user_message(request: &serde_json::Value, expected: &str) {
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "user" && message["content"] == expected),
        "provider request did not contain user message {expected:?}: {request}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipe_prompt_combines_explicit_prompt_and_piped_context() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (_, seat) = seed_workspace(&data, &home, &project_root).await;
    pin_route_b_then_change_default(&data, &home, seat, &provider);

    let direct = hull_command(&data, &home)
        .current_dir(&project_root)
        .args(["-p", "Review this diff"])
        .output()
        .unwrap();
    assert!(
        direct.status.success(),
        "{}",
        String::from_utf8_lossy(&direct.stderr)
    );
    let direct_request =
        tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(direct_request["model"], "model-b");
    assert_pipe_user_message(&direct_request, "Review this diff");

    let mut command = hull_command(&data, &home);
    command
        .current_dir(&project_root)
        .args(["-p", "Review this diff"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"patch from stdin")
        .unwrap();
    let piped = child.wait_with_output().unwrap();
    assert!(
        piped.status.success(),
        "{}",
        String::from_utf8_lossy(&piped.stderr)
    );
    let piped_request =
        tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(piped_request["model"], "model-b");
    assert_pipe_user_message(
        &piped_request,
        "Context from stdin:\npatch from stdin\n\nReview this diff",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_route_fails_without_network_then_recovers_after_configuration() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (_, seat) = seed_workspace(&data, &home, &project_root).await;
    fs::write(
        data.join("provider-routes.json"),
        r#"{"default_route":"missing","routes":[]}"#,
    )
    .unwrap();
    let seat_id = seat.to_string();
    let failed = cli_command(&data, &home, &["seat", &seat_id, "send", "No route"]);
    assert!(!failed.status.success());
    assert!(matches!(
        provider.requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    write_routes(&data, Some("route-b"), &provider.endpoint);
    let recovered = cli_command(
        &data,
        &home,
        &["seat", &seat_id, "send", "Recovered locally"],
    );
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request["model"], "model-b");
}

async fn wait_for_provider_request(
    provider: &mut LocalProvider,
    child: std::process::Child,
) -> (std::process::Child, serde_json::Value) {
    match tokio::time::timeout(std::time::Duration::from_secs(25), provider.requests.recv()).await {
        Ok(Some(request)) => (child, request),
        Ok(None) => failed_provider_wait(child, "local provider stopped before the request"),
        Err(_) => failed_provider_wait(child, "timed out waiting for the local provider request"),
    }
}

fn failed_provider_wait(mut child: std::process::Child, reason: &str) -> ! {
    let status = child.try_wait().unwrap();
    if status.is_none() {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    panic!(
        "{reason} (exit status {status:?}); stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn create_due_routine(
    data: &Path,
    project: ProjectId,
    seat: SeatId,
    instruction: &str,
) -> hull_core::RoutineId {
    let runtime = open_test_runtime(data);
    let authored = runtime
        .author_routine_input(project, instruction.into())
        .await
        .unwrap();
    let scheduled_at =
        Timestamp::from_utc(Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(1))
            .unwrap();
    let routine = hull_core::RoutineId::new();
    runtime
        .create_routine(hull_core::CreateRoutineInput {
            scheduled_at,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Local routine verified".into(),
                    done_condition: "A terminal occurrence is recorded".into(),
                    payload: authored,
                },
                recurrence: Recurrence::OneOff { at: scheduled_at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    routine
}

async fn run_due_routine(
    data: &Path,
    home: &Path,
    provider: &mut LocalProvider,
    project: ProjectId,
    routine: hull_core::RoutineId,
) {
    let child = hull_command(data, home)
        .args(["run", "--idle-after-seconds", "30"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (mut child, request) = wait_for_provider_request(provider, child).await;
    assert_eq!(request["model"], "model-b");
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert!(status.success(), "hull run exited with {status}");
    let runtime = open_test_runtime(data);
    assert_eq!(
        runtime
            .routine(project, routine)
            .await
            .unwrap()
            .unwrap()
            .last_run
            .unwrap()
            .state,
        hull_core::RoutineLastRunState::Ok
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_routine_wake_reopens_interrupted() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    write_routes(&data, Some("route-b"), &endpoint);
    let routine = create_due_routine(&data, project, seat, "Original routine").await;
    let mut command = hull_command(&data, &home);
    command
        .args(["run", "--idle-after-seconds", "30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(25), listener.accept())
            .await
            .expect("routine provider request")
            .unwrap();
    let mut byte = [0];
    socket.read_exact(&mut byte).await.unwrap();
    let connection = rusqlite::Connection::open(data.join("hull.sqlite")).unwrap();
    let run: String = connection
        .query_row(
            "SELECT id FROM runs WHERE routine_id=?1 AND state='running'",
            [routine.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    drop(connection);
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    drop(socket);

    let runtime = open_test_runtime(&data);
    let run = hull_core::RunId::from_uuid(uuid::Uuid::parse_str(&run).unwrap());
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Interrupted);
    let sentinel_seat = SeatId::new();
    runtime
        .create_seat(project, sentinel_seat, "Sentinel".into(), "worker".into())
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let sentinel = create_due_routine(&data, project, sentinel_seat, "Sentinel routine").await;

    let mut command = hull_command(&data, &home);
    command
        .args(["run", "--idle-after-seconds", "30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut restarted = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut sentinel_socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(25), listener.accept())
            .await
            .expect("restarted scheduler must dispatch the sentinel")
            .unwrap();
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        sentinel_socket.read_exact(&mut byte).await.unwrap();
        headers.push(byte[0]);
    }
    let size = String::from_utf8_lossy(&headers)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap();
    let mut body = vec![0; size];
    sentinel_socket.read_exact(&mut body).await.unwrap();
    let body = String::from_utf8(body).unwrap();
    assert!(
        body.contains("Sentinel routine"),
        "unexpected first request: {body}"
    );
    assert!(!body.contains("Original routine"));
    let connection = rusqlite::Connection::open(data.join("hull.sqlite")).unwrap();
    let active_routine: String = connection
        .query_row(
            "SELECT routine_id FROM runs WHERE state='running'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active_routine, sentinel.to_string());
    drop(connection);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), listener.accept())
            .await
            .is_err(),
        "the killed routine must not replay after scheduler readiness"
    );
    restarted.kill().await.unwrap();
    restarted.wait().await.unwrap();
}

async fn read_request_body(socket: &mut tokio::net::TcpStream) -> String {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(socket.read_u8().await.unwrap());
    }
    let size = String::from_utf8_lossy(&headers)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap();
    let mut body = vec![0; size];
    socket.read_exact(&mut body).await.unwrap();
    String::from_utf8(body).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_host_chat_wake_reopens_interrupted_without_replay() {
    killed_chat_wake_reopens_interrupted_without_replay(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_project_chat_wake_reopens_interrupted_without_replay() {
    killed_chat_wake_reopens_interrupted_without_replay(true).await;
}

async fn killed_chat_wake_reopens_interrupted_without_replay(project_chat: bool) {
    use hull_core::{
        Actor, AnswerOrigin, AwayIntervalId, CommandId, DecisionAnswer, DecisionResponsePayload,
        DecisionValue, MessageId, PresenceMode, RunId, SetPresenceInput, WakeId,
    };
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_turn};
    use hull_runtime::{
        AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput,
        SeatMessageExecution,
    };

    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    write_routes(&data, Some("route-b"), &endpoint);
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask-once",
            "project.ask_user",
            serde_json::json!({"question":"Which direction?", "options":["North", "South"]}),
        ),
        text_turn("Waiting for the answer."),
    ]));
    let runtime = Runtime::new(
        Store::open(data.join("hull.sqlite")).unwrap(),
        data.join("artifacts"),
        vec![Route::new(
            RouteId::from("route-b"),
            ProviderId::from("cli-test-provider"),
            "https://example.invalid",
            "model-b",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "scripted".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let chat_project = project_chat.then_some(project);
    let chat_seat = if let Some(project) = chat_project {
        runtime.pin_project_roots().await.unwrap();
        runtime.ensure_default_project_lead(project).await.unwrap();
        runtime
            .project_lead_designation(project)
            .await
            .unwrap()
            .seat
            .unwrap()
    } else {
        SeatId::HULL_LEAD
    };
    let work = if let Some(project) = chat_project {
        let task = hull_core::TaskId::new();
        runtime
            .create_work(hull_core::CreateWorkInput {
                task,
                scope: Scope::of_project(project),
                title: "Earlier work".into(),
                outcome: "Finish earlier work".into(),
                done_condition: "Earlier work is finished".into(),
                owner: chat_seat,
            })
            .await
            .unwrap();
        let evidence = runtime
            .write_work_execution_input_artifact(
                project,
                task,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Earlier evidence".into(),
                    }],
                )],
            )
            .await
            .unwrap();
        runtime
            .complete_work_with_evidence(project, task, chat_seat, vec![evidence])
            .await
            .unwrap();
        Some((Scope::of_project(project), task))
    } else {
        None
    };
    let source = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: chat_seat,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Choose a direction".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: source,
                    work,
                    route: RouteId::from("route-b"),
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
    let context = match chat_project {
        Some(project) => DecisionReadContext::for_local_user(vec![project]).unwrap(),
        None => DecisionReadContext::for_local_user_including_host(Vec::new()),
    };
    let inbox = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let [question] = inbox.decisions.as_slice() else {
        panic!("one chat question expected")
    };
    assert_eq!(question.request.origin.task, None);
    let option = &question.request.response_options[0];
    let wake = WakeId::new();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: question.request.id,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option.id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text(option.label.clone()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: Some(wake),
    };
    runtime.answer_decision(answer.clone()).await.unwrap();
    runtime.answer_decision(answer).await.unwrap();
    if let Some(project) = chat_project {
        let pending = runtime
            .pending_wakes_due(project, hull_core::Timestamp::now(), 10)
            .await
            .unwrap();
        assert!(pending.iter().any(|candidate| candidate.id == wake
            && matches!(
                candidate.target,
                hull_core::WakeTarget::ProjectChat { project: target, source_run, seat: owner }
                    if target == project && source_run == source && owner == chat_seat
            )));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let mut command = hull_command(&data, &home);
    command
        .args(["run", "--idle-after-seconds", "30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(25), listener.accept())
            .await
            .expect("chat wake provider request")
            .unwrap();
    let body = read_request_body(&mut socket).await;
    assert!(body.contains("Which direction?"));
    assert!(body.contains("North"));
    let connection = rusqlite::Connection::open(data.join("hull.sqlite")).unwrap();
    let state: String = connection
        .query_row(
            "SELECT state FROM wake_intents WHERE id=?1",
            [wake.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "delivered");
    let run: String = connection
        .query_row(
            "SELECT id FROM runs WHERE project_id IS ?1 AND state='running'",
            [chat_project.map(|id| id.to_string())],
            |row| row.get(0),
        )
        .unwrap();
    drop(connection);
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    drop(socket);
    let runtime = open_test_runtime(&data);
    let run = RunId::from_uuid(uuid::Uuid::parse_str(&run).unwrap());
    assert_eq!(
        runtime
            .run_record(chat_project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Interrupted
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let sentinel = create_due_routine(&data, project, seat, "Sentinel after chat wake").await;
    let mut command = hull_command(&data, &home);
    command
        .args(["run", "--idle-after-seconds", "30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut restarted = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(25), listener.accept())
            .await
            .expect("sentinel request proves scheduler dispatch")
            .unwrap();
    let body = read_request_body(&mut socket).await;
    assert!(body.contains("Sentinel after chat wake"));
    let connection = rusqlite::Connection::open(data.join("hull.sqlite")).unwrap();
    let active: String = connection
        .query_row(
            "SELECT routine_id FROM runs WHERE state='running'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active, sentinel.to_string());
    drop(connection);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), listener.accept())
            .await
            .is_err(),
        "chat wake must not replay after scheduler dispatch"
    );
    restarted.kill().await.unwrap();
    restarted.wait().await.unwrap();

    if project_chat {
        let mut provider = local_provider().await;
        write_routes(&data, Some("route-b"), &provider.endpoint);
        let message = "Continue explicitly after the interrupted project chat";
        let output = cli_command(
            &data,
            &home,
            &["seat", &chat_seat.to_string(), "send", message],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let request =
            tokio::time::timeout(std::time::Duration::from_secs(5), provider.requests.recv())
                .await
                .unwrap()
                .unwrap();
        assert_pipe_user_message(&request, message);
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["completed"], true);
        assert_ne!(result["run"], serde_json::json!(run));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn due_one_off_routine_runs_after_restart_on_the_pinned_route() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    pin_route_b_then_change_default(&data, &home, seat, &provider);
    let routine = create_due_routine(&data, project, seat, "Complete the scheduled check").await;
    run_due_routine(&data, &home, &mut provider, project, routine).await;
}
