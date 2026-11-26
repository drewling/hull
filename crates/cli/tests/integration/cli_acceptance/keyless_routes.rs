use super::*;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

async fn fixture() -> (
    TempDir,
    ProjectId,
    SeatId,
    String,
    mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let project_root = root.path().join("project");
    fs::create_dir(&project_root).unwrap();
    let project = ProjectId::new();
    fs::write(data.join("project-id"), project.as_uuid().to_string()).unwrap();
    let runtime = Runtime::new(
        Store::open(data.join("hull.sqlite")).unwrap(),
        data.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime
        .create_project(project, "Scratch".into(), project_root)
        .await
        .unwrap();
    let seat = SeatId::new();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sender, received) = mpsc::unbounded_channel();
    tokio::spawn(serve(listener, sender));
    (root, project, seat, endpoint, received)
}

async fn serve(listener: TcpListener, sender: mpsc::UnboundedSender<serde_json::Value>) {
    while let Ok((mut socket, _)) = listener.accept().await {
        let sender = sender.clone();
        tokio::spawn(async move {
            let mut headers = Vec::new();
            let mut byte = [0_u8; 1];
            while !headers.ends_with(b"\r\n\r\n") {
                if socket.read_exact(&mut byte).await.is_err() {
                    return;
                }
                headers.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&headers);
            let length = text
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            if socket.read_exact(&mut body).await.is_err() {
                return;
            }
            sender.send(serde_json::from_slice(&body).unwrap()).unwrap();
            let payload = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"local reply\"},\"finish_reason\":null}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
    }
}

fn configured(root: &TempDir, endpoint: &str, key_env: Option<&str>) {
    let mut route = serde_json::json!({"id":"local","provider_id":"ollama","provider":"chat_completions","endpoint":endpoint,"model":"test"});
    if let Some(key_env) = key_env {
        route["api_key_env"] = key_env.into();
    }
    fs::write(
        root.path().join("data/provider-routes.json"),
        serde_json::json!({"default_route":"local","routes":[route]}).to_string(),
    )
    .unwrap();
}

async fn command(root: &TempDir, args: &[&str]) -> std::process::Output {
    let home = root.path().join("home");
    let repository = root.path().join("empty-repository");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(repository.join("crates/runtime")).unwrap();
    fs::write(repository.join("Cargo.toml"), "[workspace]\n").unwrap();
    fs::write(repository.join("crates/runtime/Cargo.toml"), "[package]\n").unwrap();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"));
    command
        .kill_on_drop(true)
        .current_dir(root.path().join("project"))
        .args(args)
        .env("HULL_DATA_DIR", root.path().join("data"))
        .env("HULL_REPO_ROOT", repository)
        .env(
            "HULL_KEYCHAIN_SERVICE_SUFFIX",
            root.path().file_name().unwrap(),
        )
        .env("HOME", home)
        .env("SHELL", "/bin/sh")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .env_remove("HULL_TEST_MISSING_KEY_FOR_ROUTE");
    tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .expect("CLI fixture timed out")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipe_sends_to_explicit_keyless_route() {
    let (root, _, _, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let output = command(&root, &["-p", "Hello"]).await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("local reply"));
    tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_create_runs_with_explicit_keyless_route() {
    let (root, project, seat, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let output = command(
        &root,
        &[
            "work",
            "create",
            "--project",
            &project.to_string(),
            "--seat",
            &seat.to_string(),
            "Do work",
            "--json",
        ],
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["run_status"], "completed");
    tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_pipe_run_reopens_interrupted_and_accepts_a_new_prompt() {
    let (root, _, _, _, _) = fixture().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    configured(&root, &endpoint, None);
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "Hold this request"])
        .current_dir(root.path().join("project"))
        .env("HULL_DATA_DIR", root.path().join("data"))
        .env(
            "HULL_KEYCHAIN_SERVICE_SUFFIX",
            root.path().file_name().unwrap(),
        )
        .env("HOME", home)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(15), listener.accept())
        .await
        .expect("provider request started")
        .unwrap();
    let mut byte = [0];
    socket.read_exact(&mut byte).await.unwrap();
    let connection = rusqlite::Connection::open(root.path().join("data/hull.sqlite")).unwrap();
    let (run, project): (String, Option<String>) = connection
        .query_row(
            "SELECT id, project_id FROM runs WHERE state='running'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    drop(connection);
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    drop(socket);

    let (runtime, _) = cli::open_runtime(&root.path().join("data")).await.unwrap();
    let run = hull_core::RunId::from_uuid(uuid::Uuid::parse_str(&run).unwrap());
    let project = project.map(|id| ProjectId::from_uuid(uuid::Uuid::parse_str(&id).unwrap()));
    let record = runtime.run_record(project, run).await.unwrap().unwrap();
    assert_eq!(record.state, hull_core::RunState::Interrupted);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .is_err(),
        "reopen must not replay the provider request"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let (sender, mut received) = mpsc::unbounded_channel();
    let server = tokio::spawn(serve(listener, sender));
    let continued = command(&root, &["-p", "Continue with a new prompt"]).await;
    assert!(
        continued.status.success(),
        "{}",
        String::from_utf8_lossy(&continued.stderr)
    );
    assert!(String::from_utf8_lossy(&continued.stdout).contains("local reply"));
    let request = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "user" && message["content"] == "Continue with a new prompt"
            })
    );
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn completed_tool_effect_survives_process_kill_and_reopen() {
    tool_effect_survives_process_kill(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_tool_effect_survives_process_kill_and_reopen() {
    tool_effect_survives_process_kill(true).await;
}

async fn tool_effect_survives_process_kill(interrupt_tool: bool) {
    let (root, _, _, _, _) = fixture().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    configured(&root, &endpoint, None);
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let marker = root.path().join("effect.txt");
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "Perform the test action"])
        .current_dir(root.path().join("project"))
        .env("HULL_DATA_DIR", root.path().join("data"))
        .env(
            "HULL_KEYCHAIN_SERVICE_SUFFIX",
            root.path().file_name().unwrap(),
        )
        .env("HOME", home)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut first, _) = tokio::time::timeout(Duration::from_secs(15), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut byte = [0];
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        first.read_exact(&mut byte).await.unwrap();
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
    first.read_exact(&mut body).await.unwrap();
    let command = if interrupt_tool {
        format!("printf x >> '{}'; exec /bin/sleep 4", marker.display())
    } else {
        format!("printf x >> '{}'", marker.display())
    };
    let arguments = serde_json::json!({"action":"run", "command":command}).to_string();
    let event = serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_once","type":"function","function":{"name":"shell","arguments":arguments}}]},"finish_reason":null}]});
    let payload = format!(
        "data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    first.write_all(response.as_bytes()).await.unwrap();
    drop(first);
    let second = if interrupt_tool {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("tool must start and append before the kill");
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "tool must remain in flight"
        );
        None
    } else {
        let (mut second, _) = tokio::time::timeout(Duration::from_secs(15), listener.accept())
            .await
            .expect("provider request after tool result")
            .unwrap();
        second.read_exact(&mut byte).await.unwrap();
        Some(second)
    };
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    let connection = rusqlite::Connection::open(root.path().join("data/hull.sqlite")).unwrap();
    let (run, project): (String, Option<String>) = connection
        .query_row(
            "SELECT id, project_id FROM runs WHERE state='running'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    drop(connection);
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    drop(second);
    if interrupt_tool {
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    let (runtime, _) = cli::open_runtime(&root.path().join("data")).await.unwrap();
    let run = hull_core::RunId::from_uuid(uuid::Uuid::parse_str(&run).unwrap());
    let project = project.map(|id| ProjectId::from_uuid(uuid::Uuid::parse_str(&id).unwrap()));
    assert_eq!(
        runtime
            .run_record(project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Interrupted
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_missing_environment_key_never_sends_pipe_request() {
    let (root, _, _, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, Some("HULL_TEST_MISSING_KEY_FOR_ROUTE"));
    let output = command(&root, &["-p", "Hello"]).await;
    assert!(!output.status.success());
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_missing_environment_key_never_sends_work_request() {
    let (root, project, seat, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, Some("HULL_TEST_MISSING_KEY_FOR_ROUTE"));
    let output = command(
        &root,
        &[
            "work",
            "create",
            "--project",
            &project.to_string(),
            "--seat",
            &seat.to_string(),
            "Do work",
            "--json",
        ],
    )
    .await;
    assert!(!output.status.success());
    assert!(matches!(
        received.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}
