use super::*;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};

async fn scratch_workspace() -> (TempDir, ProjectId, SeatId) {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let project_root = root.path().join("project");
    fs::create_dir(&project_root).unwrap();
    let project = ProjectId::new();
    fs::write(data.join("project-id"), project.as_uuid().to_string()).unwrap();
    let runtime = Runtime::open_local(&data).await.unwrap();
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
    (root, project, seat)
}

async fn fixture() -> (
    TempDir,
    ProjectId,
    SeatId,
    String,
    mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (root, project, seat) = scratch_workspace().await;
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
            if String::from_utf8_lossy(&body).contains("Fail this work") {
                let refusal =
                    "HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                socket.write_all(refusal.as_bytes()).await.unwrap();
                return;
            }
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

fn assert_no_pending_request(listener: TcpListener) -> TcpListener {
    let listener = listener.into_std().unwrap();
    assert!(matches!(
        listener.accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
    TcpListener::from_std(listener).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn killed_pipe_run_reopens_interrupted_and_accepts_a_new_prompt() {
    let (root, _, _) = scratch_workspace().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    configured(&root, &endpoint, None);
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "Hold this request"])
        .current_dir(root.path().join("project"))
        .env("HULL_DATA_DIR", root.path().join("data"))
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let listener = assert_no_pending_request(listener);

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
    let (root, _, _) = scratch_workspace().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    configured(&root, &endpoint, None);
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let marker = root.path().join("effect.txt");
    let barrier_listener = if interrupt_tool {
        Some(TcpListener::bind("127.0.0.1:0").await.unwrap())
    } else {
        None
    };
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "Perform the test action"])
        .current_dir(root.path().join("project"))
        .env("HULL_DATA_DIR", root.path().join("data"))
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
    let command = if let Some(listener) = &barrier_listener {
        format!(
            "printf x >> '{}'; exec /usr/bin/nc 127.0.0.1 {}",
            marker.display(),
            listener.local_addr().unwrap().port()
        )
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
    let second = if let Some(listener) = &barrier_listener {
        let (socket, _) = tokio::time::timeout(Duration::from_secs(15), listener.accept())
            .await
            .expect("tool reached the blocking barrier after its side effect")
            .unwrap();
        assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
        Some(socket)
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
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(assert_no_pending_request(listener));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_commands_keep_their_output_when_an_mcp_server_is_slow_to_close() {
    let (root, _, seat, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py");
    // The server connects here as it exits and waits to be released, which never happens.
    let gate = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let seat = seat.as_uuid().to_string();
    for slow in [false, true] {
        let mut environment = serde_json::json!({});
        if slow {
            environment = serde_json::json!({
                "MCP_EXIT_NOTIFY": gate.local_addr().unwrap().to_string(),
                "MCP_EXIT_GATE": "1",
            });
        }
        fs::write(
            root.path().join("data/mcp.json"),
            serde_json::json!({"mcpServers": {"fixture": {
                "command": "python3",
                "args": [server, "stdio"],
                "cwd": root.path(),
                "env": environment,
            }}})
            .to_string(),
        )
        .unwrap();
        for args in [
            &["-p", "Reply once"][..],
            &["--json", "seat", &seat, "send", "Reply once"][..],
        ] {
            let output = command(&root, args).await;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{args:?}: {stderr}");
            if args[0] == "-p" {
                assert_eq!(stdout, "local reply\n");
            } else {
                let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(value["completed"], true, "{stdout}");
            }
            assert_eq!(
                stderr.contains("MCP session shutdown failed"),
                slow,
                "{args:?}: {stderr}"
            );
            let request = received.try_recv().unwrap().to_string();
            assert!(request.contains("mcp__fixture__echo"), "{request}");
            assert!(received.try_recv().is_err(), "{args:?} was sent again");
        }
    }
    let connection = rusqlite::Connection::open(root.path().join("data/hull.sqlite")).unwrap();
    let completed: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE state='completed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(completed, 4);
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
async fn mcp_client_submits_work_to_the_open_app_and_reads_the_answer() {
    let (root, project, _, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let data = root.path().join("data");
    let detached = command(&root, &["work", "create", "--detach", "Needs the app"]).await;
    assert!(!detached.status.success());
    assert!(String::from_utf8_lossy(&detached.stderr).contains("needs Hull open"));

    let mut client = tokio::process::Command::new(env!("CARGO_BIN_EXE_hull"))
        .arg("mcp")
        .current_dir(root.path().join("project"))
        .env("HULL_DATA_DIR", &data)
        .env("HOME", root.path().join("home"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut io = McpClient {
        stdin: client.stdin.take().unwrap(),
        stdout: BufReader::new(client.stdout.take().unwrap()).lines(),
        next_id: 0,
    };
    let tool = |name: &str, arguments: serde_json::Value| serde_json::json!({"name": name, "arguments": arguments});

    let off = io
        .call("tools/call", tool("list_projects", serde_json::json!({})))
        .await;
    assert_eq!(off["result"]["isError"], true);
    assert!(
        off["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Hull MCP access is off")
    );
    fs::write(data.join("preferences.json"), r#"{"hull_mcp_server":true}"#).unwrap();

    let closed = io
        .call("tools/call", tool("list_projects", serde_json::json!({})))
        .await;
    assert_eq!(closed["result"]["isError"], true);
    assert!(
        closed["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Hull is not open")
    );

    let (runtime, _) = cli::open_runtime(&data).await.unwrap();
    let contexts = Arc::new(hull_runtime::ProjectRuntimeContexts::new(
        Some(data.clone()),
        runtime.clone(),
    ));
    let stop = tokio_util::sync::CancellationToken::new();
    let app = tokio::spawn(cli::serve_cli(
        runtime.clone(),
        contexts,
        data.clone(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !data.join("hull.sock").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let initialized = io.call(
        "initialize",
        serde_json::json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    )
    .await;
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    io.stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .await
        .unwrap();
    let listed = io.call("tools/list", serde_json::json!({})).await;
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(names, ["list_projects", "submit_work", "work_status"]);

    let text = |answer: &serde_json::Value| -> serde_json::Value {
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let projects = text(
        &io.call(
            "tools/call",
            tool("list_projects", serde_json::json!({ "offset": 0 })),
        )
        .await,
    );
    assert!(projects.to_string().contains(&project.to_string()));
    let submitted = text(
        &io.call(
            "tools/call",
            tool(
                "submit_work",
                serde_json::json!({"project": project.to_string(), "prompt": "Summarize the project"}),
            ),
        )
        .await,
    );
    let task = submitted["task"].as_str().unwrap().to_owned();
    let work_id = submitted["work_id"].as_str().unwrap().to_owned();
    let request = tokio::time::timeout(Duration::from_secs(20), received.recv())
        .await
        .expect("the app started the work")
        .unwrap();
    assert!(request.to_string().contains("Summarize the project"));

    let status = io.wait_for_status(&work_id, "completed").await;
    assert!(status["result"].as_str().unwrap().contains("local reply"));
    let task_id = hull_core::TaskId::from_uuid(uuid::Uuid::parse_str(&task).unwrap());
    assert_eq!(
        runtime
            .work_snapshot(project, task_id, 10)
            .await
            .unwrap()
            .state,
        hull_core::TaskState::Completed
    );

    // A run the provider refuses leaves the work blocked with the error.
    let failing = text(
        &io.call(
            "tools/call",
            tool(
                "submit_work",
                serde_json::json!({"project": project.to_string(), "prompt": "Fail this work"}),
            ),
        )
        .await,
    );
    let blocked = io
        .wait_for_status(failing["work_id"].as_str().unwrap(), "blocked")
        .await;
    assert!(
        blocked["blocked_reason"]
            .as_str()
            .unwrap()
            .starts_with("Could not run this work: "),
        "{blocked}"
    );

    drop(io);
    assert!(client.wait().await.unwrap().success());
    stop.cancel();
    app.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct McpClient {
    stdin: tokio::process::ChildStdin,
    stdout: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next_id: u64,
}

impl McpClient {
    async fn call(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next_id += 1;
        let request = serde_json::json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        self.stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let line = tokio::time::timeout(Duration::from_secs(20), self.stdout.next_line())
            .await
            .expect("MCP answer")
            .unwrap()
            .unwrap();
        let answer: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], self.next_id);
        answer
    }

    async fn wait_for_status(&mut self, work_id: &str, wanted: &str) -> serde_json::Value {
        let arguments =
            serde_json::json!({"name": "work_status", "arguments": {"work_id": work_id}});
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let answer = self.call("tools/call", arguments.clone()).await;
                assert_eq!(answer["result"]["isError"], false, "{answer}");
                let text = answer["result"]["content"][0]["text"].as_str().unwrap();
                let status: serde_json::Value = serde_json::from_str(text).unwrap();
                if status["status"] == wanted {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("work did not become {wanted}"))
    }
}
