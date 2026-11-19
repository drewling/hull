use super::*;
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineRevision, Scope,
    SeatModelRoute, SeatModelTarget, Timestamp,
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
        .create_project(
            CommandId::new(),
            project,
            "CLI acceptance".into(),
            root.to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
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
        SeatModelTarget::Explicit(SeatModelRoute::new("route-b").unwrap())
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

async fn create_due_routine(data: &Path, project: ProjectId, seat: SeatId) -> hull_core::RoutineId {
    let runtime = open_test_runtime(data);
    let authored = runtime
        .author_routine_input(project, "Complete the scheduled check".into())
        .await
        .unwrap();
    let scheduled_at =
        Timestamp::from_utc(Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(1))
            .unwrap();
    let routine = hull_core::RoutineId::new();
    runtime
        .create_routine(hull_core::CreateRoutineInput {
            command_id: CommandId::new(),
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
async fn due_one_off_routine_runs_after_restart_on_the_pinned_route() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    let mut provider = local_provider().await;
    let (project, seat) = seed_workspace(&data, &home, &project_root).await;
    pin_route_b_then_change_default(&data, &home, seat, &provider);
    let routine = create_due_routine(&data, project, seat).await;
    run_due_routine(&data, &home, &mut provider, project, routine).await;
}
