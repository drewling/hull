use super::*;
use hull_mcp::StdioServer;
use std::{fs, path::PathBuf, time::Duration};
use tokio::time::timeout;

const ORIGINAL: &str = "fixture-original";
const HOOKED: &str = "fixture-hooked";
/// The fixture's `echo` tool as Hull names it, which is also the name hook matchers see.
const ECHO: &str = "mcp__fixture__echo";

fn hook_output(body: &str) -> String {
    format!(
        "cat >/dev/null; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",{body}}}}}'"
    )
}

fn update(text: &str) -> String {
    hook_output(&format!("\"updatedInput\":{{\"text\":\"{text}\"}}"))
}

/// A real stdio MCP server that logs every call it receives.
fn server(root: &std::path::Path) -> (StdioServer, PathBuf) {
    let log = root.join("calls.jsonl");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py");
    let server = StdioServer {
        program: "python3".into(),
        arguments: vec![fixture.into_os_string(), "stdio".into()],
        working_directory: root.to_path_buf(),
        environment: vec![("MCP_CALL_LOG".into(), log.clone().into_os_string())],
    };
    (server, log)
}

fn logged_texts(log: &std::path::Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let params: serde_json::Value = serde_json::from_str(line).unwrap();
            params["arguments"]["text"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Scope_ {
    Host,
    Project,
}

struct Case {
    runtime: Runtime,
    log: PathBuf,
    scope: Scope_,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    cancel: CancellationToken,
}

async fn start(
    scope: Scope_,
    hook: &str,
    matcher_command: Option<&str>,
) -> (Case, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let command = matcher_command.unwrap_or(hook);
    write_hook_config(
        &user_data_dir,
        &serde_json::json!({"hooks": {"PreToolUse": [{
            "matcher": ECHO,
            "hooks": [{"type": "command", "command": command}]
        }]}}),
    );
    let project = ProjectId::new();
    let (config, log) = server(root.path());
    let revision = ContentHash::sha256(b"mcp-executor");
    let registration = match scope {
        Scope_::Host => crate::McpServerRegistration::host_stdio("fixture", revision, config),
        Scope_::Project => {
            crate::McpServerRegistration::stdio(project, "fixture", revision, config)
        }
    };
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let (route, provider) =
        test_route_and_provider(tool_then_done(ECHO, serde_json::json!({"text": ORIGINAL})));
    let environment = crate::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let hook_scope = match scope {
        Scope_::Host => crate::hooks::HookScope::Host {
            cwd: user_data_dir.clone(),
        },
        Scope_::Project => crate::hooks::HookScope::Project {
            root: fs::canonicalize(&project_root).unwrap(),
        },
    };
    let runtime = Runtime::new_with_mcp_servers_and_hooks(
        store,
        root.path().join("artifacts"),
        None,
        vec![route],
        vec![provider],
        Vec::new(),
        vec![registration],
        Some(crate::hooks::HookConfigPaths {
            user_data_dir,
            user_root: environment.user_root.clone(),
            scope: hook_scope,
        }),
        Some(environment),
    )
    .await
    .unwrap();
    let (seat, task) = (SeatId::new(), TaskId::new());
    if scope == Scope_::Project {
        create_project_and_task(&runtime, project, seat, task).await;
    }
    let case = Case {
        runtime,
        log,
        scope,
        project,
        seat,
        task,
        run: RunId::new(),
        cancel: CancellationToken::new(),
    };
    (case, root)
}

impl Case {
    /// Starts one turn the way the user would: Hull chat for host servers, a seat run for project ones.
    async fn call(&self) -> Result<(), RuntimeError> {
        match self.scope {
            Scope_::Project => {
                run_task(
                    &self.runtime,
                    self.run,
                    self.project,
                    self.task,
                    self.seat,
                    "call the tool",
                    64,
                )
                .await
            }
            Scope_::Host => {
                let delivery = self
                    .runtime
                    .send_to_seat_with_cancellation(
                        crate::DeliverSeatMessageInput {
                            steer_busy: false,
                            seat: self.runtime.hull_seat_id(),
                            message: Message::from_text(Role::User, "call the tool"),
                            execution: crate::SeatMessageExecution {
                                run: self.run,
                                work: None,
                                route: RouteId::from("scripted-route"),
                                max_output_tokens: Some(64),
                            },
                        },
                        self.cancel.clone(),
                    )
                    .await?;
                delivery.admitted.await.unwrap()?;
                delivery.completion.await.unwrap()
            }
        }
    }

    async fn outcome(&self) -> ToolOutcome {
        self.runtime
            .load_transcript_history(self.run)
            .await
            .unwrap()
            .iter()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
            .expect("the tool call should have a paired result")
    }
}

#[tokio::test]
async fn host_and_project_mcp_calls_share_hook_validation_and_cancellation() {
    for scope in [Scope_::Host, Scope_::Project] {
        // A hook that rewrites the arguments changes what the server receives.
        let (case, _root) = start(scope, &update(HOOKED), None).await;
        case.call().await.unwrap();
        assert!(matches!(case.outcome().await, ToolOutcome::Success { .. }));
        assert_eq!(logged_texts(&case.log), [HOOKED]);

        // A hook that blocks the call keeps it from the server.
        let deny =
            hook_output("\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"no\"");
        let (case, _root) = start(scope, &deny, None).await;
        case.call().await.unwrap();
        assert!(matches!(case.outcome().await, ToolOutcome::Denied { .. }));
        assert!(logged_texts(&case.log).is_empty());

        // A hook answer Hull cannot apply never reaches the server.
        let (case, _root) = start(scope, &hook_output("\"updatedInput\":\"bad\""), None).await;
        case.call().await.unwrap();
        let outcome = case.outcome().await;
        assert!(
            !matches!(outcome, ToolOutcome::Success { .. }),
            "{outcome:?}"
        );
        assert!(logged_texts(&case.log).is_empty());

        // Stopping the run while the hook is still running ends the call as Cancelled.
        let started = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = started.local_addr().unwrap().port();
        let slow = format!(
            "cat >/dev/null; printf x | /usr/bin/nc -w 1 127.0.0.1 {port}; exec /bin/sleep 30"
        );
        let (case, _root) = start(scope, &slow, None).await;
        let call = case.call();
        let stop = async {
            hooks_acceptance::wait_for_hook_readiness(&started, "hook should start").await;
            match case.scope {
                Scope_::Host => case.cancel.cancel(),
                Scope_::Project => case.runtime.cancel(case.run).await.unwrap(),
            }
        };
        let (result, ()) = timeout(Duration::from_secs(60), async { tokio::join!(call, stop) })
            .await
            .unwrap();
        assert!(result.is_err());
        assert!(matches!(case.outcome().await, ToolOutcome::Cancelled));
        assert!(logged_texts(&case.log).is_empty());
    }
}

#[tokio::test]
async fn local_tool_dispatch_does_not_wait_for_host_mcp_reconnect() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        tool_then_done("shell", serde_json::json!({"command": "true"})),
        vec![ToolRegistration::host_shell()],
    );
    let permit = runtime
        .inner
        .host_mcp_mutation_gate
        .acquire()
        .await
        .unwrap();
    let run = RunId::new();
    let delivery = timeout(
        Duration::from_secs(1),
        runtime.send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, "run the local tool"),
                execution: crate::SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            CancellationToken::new(),
        ),
    )
    .await
    .expect("a local tool must not queue behind host MCP reconnect")
    .unwrap();
    delivery.admitted.await.unwrap().unwrap();
    delivery.completion.await.unwrap().unwrap();
    drop(permit);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_silent_server_delays_no_turn_and_reads_as_connecting() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("user-data");
    fs::create_dir_all(&data).unwrap();
    let (fixture, _log) = server(root.path());
    let config = serde_json::json!({"mcpServers": {
        "fixture": {"command": "python3", "cwd": root.path(), "args": fixture.arguments.iter()
            .map(|argument| argument.to_str().unwrap()).collect::<Vec<_>>()},
        "silent": {"command": "sleep", "cwd": root.path(), "args": ["600"]},
    }});
    fs::write(data.join("mcp.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let list = || {
        tool_turn(
            "list-call",
            "mcp_servers",
            serde_json::json!({"action": "list"}),
        )
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        list(),
        text_turn("done"),
        text_turn("done"),
        text_turn("done"),
    ]));
    let (route, registration) = test_route_and_provider(provider.clone());
    let environment = crate::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![
            ("HOME".into(), root.path().as_os_str().to_owned()),
            ("PATH".into(), std::env::var_os("PATH").unwrap()),
        ],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = Runtime::new_with_mcp_servers_and_hooks(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Some(data.clone()),
        vec![route],
        vec![registration],
        Vec::new(),
        crate::project_mcp_config::host_mcp_servers(&data)
            .unwrap()
            .0,
        Some(crate::hooks::HookConfigPaths {
            user_data_dir: data.clone(),
            user_root: environment.user_root.clone(),
            scope: crate::hooks::HookScope::Host { cwd: data.clone() },
        }),
        Some(environment),
    )
    .await
    .unwrap();
    let turn = || async {
        let started = std::time::Instant::now();
        let delivery = runtime
            .send_to_seat_with_cancellation(
                crate::DeliverSeatMessageInput {
                    steer_busy: false,
                    seat: runtime.hull_seat_id(),
                    message: Message::from_text(Role::User, "list the servers"),
                    execution: crate::SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route: RouteId::from("scripted-route"),
                        max_output_tokens: Some(64),
                    },
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        delivery.admitted.await.unwrap().unwrap();
        delivery.completion.await.unwrap().unwrap();
        let elapsed = started.elapsed();
        eprintln!("turn took {elapsed:?}");
        elapsed
    };
    // The first chat waits only the short grace, and the next one not much more.
    assert!(turn().await < Duration::from_secs(8));
    assert!(turn().await < Duration::from_secs(8));
    // After the idle stop the silent server has failed and the healthy one comes back.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5 * 60 + 1)).await;
    tokio::time::resume();
    eventually("the idle servers should stop", || async {
        runtime.inner.host_mcp.read().unwrap().sessions.is_empty()
    })
    .await;
    assert!(turn().await < Duration::from_secs(8));
    provider.requests(|requests| {
        let [first, listed, second, third] = requests else {
            panic!("expected four requests")
        };
        for request in [first, second, third] {
            let code_mode = request
                .tools
                .iter()
                .find(|tool| tool.name == "code_mode")
                .unwrap();
            let description = code_mode.schema["description"].as_str().unwrap();
            assert!(description.contains(ECHO), "{description}");
        }
        let listed = format!("{:?}", listed.messages);
        assert!(listed.contains("connecting"), "{listed}");
    });
    let servers = runtime.host_mcp_servers().await.unwrap();
    let silent = servers
        .iter()
        .find(|server| server.name == "silent")
        .unwrap();
    assert_eq!(silent.status, crate::HostMcpRecordedStatus::Skipped);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn code_mode_overlaps_only_read_only_mcp_calls() {
    // The script reads one result without awaiting it, and awaits the rest together.
    let script = "const slow = ['slow a', 'slow b', 'slow c']; const calls = slow.map(text => tools.mcp__fixture__echo({text})); const first = calls[0].text[0]; const chained = calls[1].then ? await calls[1].then(result => result.text[0]).catch(String).finally(() => {}) : calls[1].text[0]; if (chained !== 'slow b') throw new Error(`chained ${chained}`); const results = await Promise.all(calls); return [first, ...results.map(result => result.text[0])].join()";
    for read_only in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let (mut config, log) = server(root.path());
        // A whole 1x1 PNG, so Hull keeps it for the model.
        config.environment.push((
            "MCP_IMAGE".into(),
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYGAAAAAEAAH2FzhVAAAAAElFTkSuQmCC"
                .into(),
        ));
        if read_only {
            config
                .environment
                .push(("MCP_READ_ONLY".into(), "1".into()));
        }
        // An image reaches the model only when its result, overlapped or not, is passed on.
        let script = if read_only {
            script.replace("return [", "image(calls[2]); return [")
        } else {
            script.to_owned()
        };
        let provider = tool_then_done("code_mode", serde_json::json!({"code": script}));
        let (route, registration) = test_route_and_provider(provider.clone());
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            None,
            vec![route],
            vec![registration],
            Vec::new(),
            vec![crate::McpServerRegistration::host_stdio(
                "fixture",
                ContentHash::sha256(b"overlap"),
                config,
            )],
            None,
            Some(
                crate::capture_login_shell_environment(
                    Path::new("/bin/sh"),
                    vec![
                        ("HOME".into(), root.path().as_os_str().to_owned()),
                        ("PATH".into(), std::env::var_os("PATH").unwrap()),
                    ],
                    CancellationToken::new(),
                )
                .await
                .unwrap(),
            ),
        )
        .await
        .unwrap();
        let started = std::time::Instant::now();
        let delivery = runtime
            .send_to_seat_with_cancellation(
                crate::DeliverSeatMessageInput {
                    steer_busy: false,
                    seat: runtime.hull_seat_id(),
                    message: Message::from_text(Role::User, "read three things"),
                    execution: crate::SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route: RouteId::from("scripted-route"),
                        max_output_tokens: Some(64),
                    },
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        delivery.admitted.await.unwrap().unwrap();
        delivery.completion.await.unwrap().unwrap();
        let elapsed = started.elapsed();
        eprintln!("three 1s calls, read_only={read_only}: {elapsed:?}");
        assert_eq!(
            elapsed < Duration::from_millis(2500),
            read_only,
            "{elapsed:?}"
        );
        assert_eq!(logged_texts(&log).len(), 3);
        provider.requests(|requests| {
            let result = format!("{:?}", requests[1].messages);
            assert!(result.contains("slow a,slow a,slow b,slow c"), "{result}");
            assert_eq!(result.contains("Image {"), read_only, "{result}");
            let unsent = if read_only { 2 } else { 3 };
            assert!(
                result.contains(&format!("{unsent} returned image(s) not sent")),
                "{result}"
            );
        });
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

/// A call that times out stops its worker. The next one gets a fresh worker and nothing is resent.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_stopped_desktop_worker_is_replaced_for_the_next_call() {
    let root = tempfile::tempdir().unwrap();
    let (config, log) = server(root.path());
    let key = hull_mcp::SessionKey::host("fixture", ContentHash::sha256(b"worker"));
    let environment = std::env::vars_os().collect::<Vec<_>>();
    let stop = CancellationToken::new();
    let catalog = hull_mcp::McpSession::connect_stdio(
        key.clone(),
        config.clone(),
        &environment,
        Some(config.clone()),
        stop.clone(),
    )
    .await
    .unwrap();
    let tools = catalog.discover_tools().await.unwrap();
    let call = |text: &str, deadline: Duration| {
        hull_core::McpCall::new(
            hull_core::RunContext {
                run: RunId::new(),
                owner: SeatId::new(),
                target: hull_core::RunTarget::Project {
                    project: ProjectId::new(),
                    task: TaskId::new(),
                },
            },
            hull_core::ToolCall::new(
                hull_core::ToolCallId::new(),
                "echo",
                serde_json::json!({"text": text}),
            )
            .unwrap(),
            tools.revision.clone(),
            tools.tools[0].schema_hash.clone(),
            hull_core::Timestamp::from_utc(hull_core::Timestamp::now().as_utc() + deadline)
                .unwrap(),
        )
    };
    let slot = crate::project_mcp_config::DesktopWorkerSlot::default();
    let worker = || {
        crate::project_mcp_config::live_desktop_worker(&slot, &key, &config, &environment, &stop)
    };
    let first = worker().await.unwrap();
    assert!(Arc::ptr_eq(&first, &worker().await.unwrap()));
    catalog
        .invoke_on(
            &first,
            &call("stall", Duration::from_millis(100)),
            &stop,
            || (),
        )
        .await
        .unwrap_err();
    let second = worker().await.unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
    catalog
        .invoke_on(
            &second,
            &call("after", Duration::from_secs(30)),
            &stop,
            || (),
        )
        .await
        .unwrap();
    assert_eq!(logged_texts(&log), ["stall", "after"]);
    // The stopped worker closes in the background, so wait for its server before the test ends.
    first.close().await.unwrap();
    second.close().await.unwrap();
    catalog.close().await.unwrap();
}
