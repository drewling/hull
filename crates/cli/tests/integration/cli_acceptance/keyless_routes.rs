use super::*;
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineRevision, Scope,
    Timestamp,
};
use std::{process::Stdio, time::Duration};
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

async fn read_body(socket: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(socket.read_u8().await.unwrap());
    }
    let length = String::from_utf8_lossy(&headers)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap();
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    body
}

async fn reply(socket: &mut tokio::net::TcpStream, payload: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
}

async fn serve(listener: TcpListener, sender: mpsc::UnboundedSender<serde_json::Value>) {
    while let Ok((mut socket, _)) = listener.accept().await {
        let sender = sender.clone();
        tokio::spawn(async move {
            let body = read_body(&mut socket).await;
            sender.send(serde_json::from_slice(&body).unwrap()).unwrap();
            if String::from_utf8_lossy(&body).contains("Fail this work") {
                let refusal =
                    "HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                socket.write_all(refusal.as_bytes()).await.unwrap();
                return;
            }
            reply(
                &mut socket,
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"local reply\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                ),
            )
            .await;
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

fn hull(root: &TempDir) -> tokio::process::Command {
    // Debug binaries load allowlisted credentials from the repository .env file.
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
        .env("HULL_DATA_DIR", root.path().join("data"))
        .env("HULL_REPO_ROOT", repository)
        .env("HOME", &home)
        .env("HULL_QA_LOCAL_PROVIDER_KEY", "local-test-only")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .env_remove("HULL_TEST_MISSING_KEY_FOR_ROUTE");
    #[cfg(unix)]
    command.env("SHELL", "/bin/sh");
    #[cfg(windows)]
    command.env("USERPROFILE", home);
    command
}

async fn command(root: &TempDir, args: &[&str]) -> std::process::Output {
    tokio::time::timeout(Duration::from_secs(30), hull(root).args(args).output())
        .await
        .expect("CLI fixture timed out")
        .unwrap()
}

async fn succeeds(root: &TempDir, args: &[&str]) -> String {
    let output = command(root, args).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    String::from_utf8(output.stdout).unwrap()
}

async fn json(root: &TempDir, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&succeeds(root, args).await).unwrap()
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
async fn killed_tool_run_reopens_interrupted_without_replay_and_accepts_a_new_prompt() {
    let (root, _, _) = scratch_workspace().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    configured(&root, &endpoint, None);
    let marker = root.path().join("effect.txt");
    let barrier = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut child = hull(&root)
        .args(["-p", "Perform the test action"])
        .spawn()
        .unwrap();
    let (mut first, _) = tokio::time::timeout(Duration::from_secs(15), listener.accept())
        .await
        .unwrap()
        .unwrap();
    read_body(&mut first).await;
    #[cfg(unix)]
    let shell = format!(
        "printf x >> '{}'; exec /usr/bin/nc 127.0.0.1 {}",
        marker.display(),
        barrier.local_addr().unwrap().port()
    );
    #[cfg(windows)]
    let shell = format!(
        "[IO.File]::AppendAllText('{}', 'x'); \
         $client = [Net.Sockets.TcpClient]::new('127.0.0.1', {}); \
         [void]$client.GetStream().ReadByte()",
        marker.display().to_string().replace('\'', "''"),
        barrier.local_addr().unwrap().port()
    );
    let arguments = serde_json::json!({"action":"run", "command":shell}).to_string();
    let event = serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_once","type":"function","function":{"name":"shell","arguments":arguments}}]},"finish_reason":null}]});
    reply(&mut first, &format!(
        "data: {event}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
    ))
    .await;
    drop(first);
    let (blocked, _) = tokio::time::timeout(Duration::from_secs(15), barrier.accept())
        .await
        .expect("tool reached the blocking barrier after its side effect")
        .unwrap();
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
    drop(blocked);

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
    let continued = succeeds(&root, &["-p", "Continue with a new prompt"]).await;
    assert!(continued.contains("local reply"));
    let request = received.try_recv().unwrap();
    assert!(request.to_string().contains("Continue with a new prompt"));
    assert!(received.try_recv().is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "x");
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_commands_keep_their_output_when_an_mcp_server_is_slow_to_close() {
    let (root, _, seat, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py");
    // Keep interpreter discovery and cold imports outside the first-turn MCP grace period.
    let python = tokio::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args([
            "-IS",
            "-c",
            "import http.server, json, sys; print(sys.executable)",
        ])
        .output()
        .await
        .unwrap();
    assert!(python.status.success(), "{python:?}");
    let python = String::from_utf8(python.stdout).unwrap();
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
                "command": python.trim(),
                "args": ["-IS", server, "stdio"],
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
            assert!(request.contains("mcp__fixture: MCP server"), "{request}");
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
async fn unusable_route_sends_nothing_then_recovers_after_configuration() {
    let (root, _, seat, endpoint, mut received) = fixture().await;
    let seat = seat.as_uuid().to_string();
    for missing_key in [false, true] {
        if missing_key {
            configured(&root, &endpoint, Some("HULL_TEST_MISSING_KEY_FOR_ROUTE"));
        } else {
            fs::write(
                root.path().join("data/provider-routes.json"),
                r#"{"default_route":"missing","routes":[]}"#,
            )
            .unwrap();
        }
        for args in [&["-p", "Hello"][..], &["seat", &seat, "send", "Hello"]] {
            assert!(!command(&root, args).await.status.success(), "{args:?}");
        }
        assert!(received.try_recv().is_err());
    }
    configured(&root, &endpoint, None);
    succeeds(&root, &["seat", &seat, "send", "Recovered locally"]).await;
    assert_eq!(received.try_recv().unwrap()["model"], "test");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipe_prompt_combines_explicit_prompt_and_piped_context() {
    let (root, _, _, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let mut child = hull(&root)
        .args(["-p", "Review this diff"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"patch from stdin").await.unwrap();
    drop(stdin);
    assert!(child.wait().await.unwrap().success());
    let request = received.try_recv().unwrap();
    let expected = "Context from stdin:\npatch from stdin\n\nReview this diff";
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "user" && message["content"] == expected),
        "{request}"
    );
}

/// Keyed routes on the local server; each route's model is its own id.
fn two_routes(root: &TempDir, default: &str, ids: &[&str], endpoint: &str) {
    let routes = ids
        .iter()
        .map(|id| serde_json::json!({"id":id,"provider_id":id,"provider":"chat_completions","endpoint":endpoint,"api_key_env":"HULL_QA_LOCAL_PROVIDER_KEY","model":id}))
        .collect::<Vec<_>>();
    fs::write(
        root.path().join("data/provider-routes.json"),
        serde_json::json!({"default_route":default,"routes":routes}).to_string(),
    )
    .unwrap();
}

async fn create_due_routine(data: &Path, project: ProjectId, seat: SeatId) -> hull_core::RoutineId {
    let runtime = Runtime::open_local(data).await.unwrap();
    let scheduled_at =
        Timestamp::from_utc(Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(1))
            .unwrap();
    let routine = hull_core::RoutineId::new();
    runtime
        .create_routine(hull_core::CreateRoutineInput {
            scheduled_at,
            definition: RoutineDefinition {
                runs_started: 0,
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::of_project(project),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Local routine verified".into(),
                    done_condition: Some("A terminal occurrence is recorded".into()),
                    instruction: "Complete the scheduled check".into(),
                },
                recurrence: Recurrence::OneOff { at: scheduled_at },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
                report_requested: false,
            },
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    routine
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_and_due_routines_keep_the_saved_route_across_processes_without_fallback() {
    let (root, project, seat, endpoint, mut received) = fixture().await;
    let data = root.path().join("data");
    let project_id = project.to_string();
    let seat_id = seat.as_uuid().to_string();
    let create = |prompt: &'static str| {
        [
            "work",
            "create",
            "--project",
            &project_id,
            "--seat",
            &seat_id,
            prompt,
            "--json",
        ]
    };
    let unconfigured = json(&root, &create("Before any route")).await;
    assert_eq!(unconfigured["status"], "queued");
    assert_eq!(unconfigured["run_status"], "not_started");
    assert_eq!(
        unconfigured["start_reason"],
        "no configured provider route; work remains queued"
    );

    two_routes(&root, "route-b", &["route-a", "route-b"], &endpoint);
    succeeds(&root, &["seat", &seat_id, "send", "/model route-b"]).await;
    two_routes(&root, "route-a", &["route-a", "route-b"], &endpoint);
    let created = json(&root, &create("Continue with the selected route")).await;
    assert_eq!(created["status"], "completed");
    assert_eq!(created["run_status"], "completed");
    assert_eq!(received.try_recv().unwrap()["model"], "route-b");
    let task = created["task"].as_str().unwrap();
    let status = json(
        &root,
        &["work", "status", task, "--project", &project_id, "--json"],
    )
    .await;
    assert_eq!(status["run"], created["run"]);
    assert_eq!(status["run_status"], "completed");
    let listed = json(&root, &["work", "list", "--project", &project_id, "--json"]).await;
    assert!(
        listed["works"]
            .as_array()
            .unwrap()
            .iter()
            .any(|work| { work["task"] == unconfigured["task"] && work["status"] == "queued" })
    );
    let routine = create_due_routine(&data, project, seat).await;
    succeeds(&root, &["run", "--idle-after-seconds", "6"]).await;
    assert_eq!(received.try_recv().unwrap()["model"], "route-b");
    let runtime = Runtime::open_local(&data).await.unwrap();
    let ran = runtime.routine(project, routine).await.unwrap().unwrap();
    assert_eq!(
        ran.last_run.unwrap().state,
        hull_core::RoutineLastRunState::Ok
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    assert!(
        !command(&root, &create("Fail this work"))
            .await
            .status
            .success()
    );
    assert_eq!(received.try_recv().unwrap()["model"], "route-b");

    two_routes(&root, "route-a", &["route-a"], &endpoint);
    let queued = json(&root, &create("Its route is gone")).await;
    assert_eq!(queued["status"], "queued");
    assert_eq!(
        queued["start_reason"],
        "the selected seat route is unavailable; work remains queued"
    );
    assert!(received.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_client_submits_work_to_the_open_app_and_reads_the_answer() {
    let (root, project, _, endpoint, mut received) = fixture().await;
    configured(&root, &endpoint, None);
    let data = root.path().join("data");
    let detached = command(&root, &["work", "create", "--detach", "Needs the app"]).await;
    assert!(!detached.status.success());
    assert!(String::from_utf8_lossy(&detached.stderr).contains("needs Hull open"));

    let mut client = hull(&root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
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
    super::wait_for_app(&data).await;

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
