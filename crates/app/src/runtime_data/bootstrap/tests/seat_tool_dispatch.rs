use super::super::{RuntimeProjectData, WorkStartPlan};
use hull_core::CreateWorkInput;
use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
use hull_runtime::{
    ConfiguredRouteSummary, HostProviderRouteSettings, ProviderRegistration, Runtime, ShutdownMode,
    host_config::host_tool_registrations,
};
use hull_runtime::{CredentialRef, ProviderId, Route, RouteId};
use serde_json::json;
use std::{fs, path::PathBuf, sync::Arc};
use tokio::io::AsyncWriteExt;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One regression scenario exercises cross-seat admission while a loopback-gated shell task is held open."
)]
async fn different_seats_start_while_a_long_shell_tool_is_running() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("project");
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    let gate_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gate_port = gate_listener.local_addr().unwrap().port();
    let gate_command =
        format!("/usr/bin/curl --fail --silent --max-time 30 http://127.0.0.1:{gate_port}/hold");

    let project = ProjectId::new();
    let seat_a = SeatId::new();
    let seat_b = SeatId::new();
    let route_id = RouteId::from("parallel-seat-route");
    let provider_id = ProviderId::from("parallel-seat-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
        Some(CredentialRef::from("fixture-credential")),
    );
    let runtime = Runtime::open_with_tools(
        temp.path(),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Parallel seat fake provider".into(),
            adapter: Arc::new(ScriptedProvider::new(vec![
                tool_calls_turn(&[(
                    "parallel-seat-shell",
                    "shell",
                    json!({"action": "run", "command": gate_command}),
                )]),
                text_turn("Second seat started"),
            ])),
        }],
        host_tool_registrations(project, &project_root, &data_dir),
        Some(crate::runtime_data::test_support::test_shell_environment(temp.path()).await),
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Parallel seat test".into(), project_root.clone())
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();
    for (seat, name, role) in [(seat_a, "Seat A", "lead"), (seat_b, "Seat B", "worker")] {
        runtime
            .create_seat(project, seat, name.to_owned(), role.to_owned())
            .await
            .unwrap();
    }

    let mut data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio::runtime::Handle::current(),
        project,
        "Parallel seat test",
    );
    data.route_settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        request_defaults: Vec::new(),
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            enabled: true,
            id: route_id,
            provider_id: "parallel-seat-provider".into(),
            credential_route: None,
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            supports_effort: true,
            allows_keyless: false,
            has_credential_metadata: true,
        }],
        provider_config_unavailable: false,
    };
    runtime
        .set_initial_host_provider_route_settings(data.route_settings.clone())
        .unwrap();

    let make_plan = |seat: SeatId, text: &str| {
        let task = TaskId::new();
        WorkStartPlan {
            create: CreateWorkInput {
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: text.into(),
                outcome: text.into(),
                done_condition: "The task completes".into(),
                owner: seat,
                input: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                )],
            },
            explicit_seat: Some(seat),
            run: RunId::new(),
        }
    };

    let mut started_a = data
        .start_work_with_progress(make_plan(seat_a, "Run the long shell fixture"), None)
        .await
        .unwrap();
    let activity = started_a
        .tool_activity
        .as_mut()
        .expect("the first run has a tool activity subscription");
    let receiver = activity.receiver_mut();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while receiver.borrow().phase != hull_runtime::ToolActivityPhase::Active {
            receiver
                .changed()
                .await
                .expect("tool activity remains open");
        }
    })
    .await
    .expect("seat A's shell tool becomes active");
    let (mut gate_connection, _) =
        tokio::time::timeout(std::time::Duration::from_secs(5), gate_listener.accept())
            .await
            .expect("seat A's shell command connects to the held response")
            .unwrap();

    let started_b = data
        .start_work_with_progress(make_plan(seat_b, "Start independent work"), None)
        .await
        .unwrap_or_else(|error| {
            panic!("seat B must start while seat A's shell tool is active: {error}")
        });
    gate_connection
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    drop(gate_connection);
    started_b.completion.await.unwrap().unwrap();
    started_a.completion.await.unwrap().unwrap();

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn app_runtime_host_records_prompt_hook_veto_without_dispatching_provider_request() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let project_root = temp.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let route_config = json!({
        "default_route": "app-hook-proof",
        "routes": [{
            "id": "app-hook-proof",
            "provider_id": "app-hook-proof-provider",
            "provider": "openai",
            "endpoint": format!("http://127.0.0.1:{port}/v1"),
            "model": "fixture-model",
            "auth": "api_key"
        }]
    });
    fs::write(
        data_dir.join("provider-routes.json"),
        serde_json::to_vec(&route_config).unwrap(),
    )
    .unwrap();
    let project = ProjectId::new();
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor.block_on(async {
        let runtime = Runtime::open_local(&data_dir).await.unwrap();
        runtime
            .create_project(
                project,
                "App hook proof".into(),
                fs::canonicalize(&project_root).unwrap(),
            )
            .await
            .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
    drop(executor);
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string()).unwrap();

    let control_listener = listener.try_clone().unwrap();
    let control_server = std::thread::spawn(move || {
        let (mut stream, _) = control_listener.accept().unwrap();
        let request = read_test_http_request(&mut stream);
        assert!(request.starts_with(b"POST /v1/responses "));
        let body = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Loopback control reached\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
            "data: [DONE]\n\n"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
    });
    let positive_control = run_app_hook_child("positive", &data_dir, true);
    assert!(
        positive_control.status.success(),
        "positive-control child failed: {}{}",
        String::from_utf8_lossy(&positive_control.stdout),
        String::from_utf8_lossy(&positive_control.stderr)
    );
    control_server.join().unwrap();

    fs::write(
        project_root.join("hooks.json"),
        r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"cat >/dev/null; exit 2"}]}]}}"#,
    )
    .unwrap();
    let veto = run_app_hook_child("veto", &data_dir, true);
    assert!(
        veto.status.success(),
        "veto child failed: {}{}",
        String::from_utf8_lossy(&veto.stdout),
        String::from_utf8_lossy(&veto.stderr)
    );

    listener.set_nonblocking(true).unwrap();
    assert!(matches!(
        listener.accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[test]
#[ignore = "subprocess helper invoked by the App hook-veto acceptance test"]
fn app_runtime_host_hook_veto_child_process() {
    let mode = std::env::var("HULL_APP_HOOK_CHILD_MODE").unwrap();
    let data_dir = PathBuf::from(std::env::var_os("HULL_APP_HOOK_DATA_DIR").unwrap());
    let project = ProjectId::from_uuid(
        uuid::Uuid::parse_str(&fs::read_to_string(data_dir.join("project-id")).unwrap()).unwrap(),
    );
    let mut host = crate::runtime_data::test_support::start_test_host(data_dir).unwrap();
    let data = host
        .selected_project_data()
        .expect("saved hook test project");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let positive = mode == "positive";
        let started = data
            .start_work_with_progress(
                app_hook_work_plan(
                    project,
                    if positive {
                        "Verify loopback provider control"
                    } else {
                        "Verify App hook veto"
                    },
                    if positive {
                        "Reach the local loopback control endpoint."
                    } else {
                        "Do not send this prompt to the provider."
                    },
                ),
                None,
            )
            .await
            .unwrap();
        let run = started.run;
        let outcome = started.completion.await.unwrap();
        // A blocked assignment ends unresolved instead of completing on the notice.
        assert_eq!(outcome.is_err(), !positive);
        let transcript = data
            .runtime
            .transcript_page(Some(project), run, None, 50, 64 * 1024)
            .await
            .unwrap();
        let transcript_dump = format!("{:?}", transcript.blocks);
        if positive {
            assert!(transcript_dump.contains("Loopback control reached"));
        } else {
            assert!(transcript_dump.contains("Prompt blocked by configured hook"));
            assert!(transcript_dump.contains("UserPromptSubmit: vetoed"));
        }
    });
    host.shutdown_and_join();
}

fn app_hook_work_plan(project: ProjectId, title: &str, prompt: &str) -> WorkStartPlan {
    WorkStartPlan {
        create: CreateWorkInput {
            task: TaskId::new(),
            scope: Scope::new(project, None, None).unwrap(),
            title: title.into(),
            outcome: "A configured prompt hook controls provider dispatch".into(),
            done_condition: "The applied hook result is visible in the transcript".into(),
            owner: SeatId::new(),
            input: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: prompt.into(),
                }],
            )],
        },
        explicit_seat: None,
        run: RunId::new(),
    }
}

fn run_app_hook_child(
    mode: &str,
    data_dir: &std::path::Path,
    with_fixture_key: bool,
) -> std::process::Output {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--ignored",
            "--exact",
            "runtime_data::bootstrap::tests::seat_tool_dispatch::app_runtime_host_hook_veto_child_process",
            "--nocapture",
        ])
        .env("HULL_APP_HOOK_CHILD_MODE", mode)
        .env("HULL_APP_HOOK_DATA_DIR", data_dir)
        .env_remove("OPENAI_API_KEY");
    if with_fixture_key {
        command.env("OPENAI_API_KEY", "fixture-only-not-a-secret");
    }
    command.output().unwrap()
}

fn read_test_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    use std::io::Read;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    let mut expected_len = None;
    loop {
        let count = stream.read(&mut chunk).unwrap();
        if count == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..count]);
        if expected_len.is_none()
            && let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n")
        {
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            expected_len = Some(header_end + 4 + content_length);
        }
        if expected_len.is_some_and(|expected| request.len() >= expected) {
            break;
        }
    }
    request
}
