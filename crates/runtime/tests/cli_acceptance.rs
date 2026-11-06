mod cli_help;
mod cli_init;
mod cli_missing_profile;
mod cli_truncation;
mod compact_cli;

use std::{
    fs,
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, DeliveryPolicy, EventCursor, Message,
    MessageId, ProjectId, ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope,
    SeatId, SourceRevision, TaskId, TranscriptCursor, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration,
    cli::{self, CliCommand, parse_args},
};
use hull_store::Store;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[test]
fn auth_status_fails_instead_of_reporting_signed_out_when_credential_metadata_is_unreadable() {
    let scratch = TempDir::new().unwrap();
    let data_dir = scratch.path().join("hull-data");
    hull_runtime::initialize_host_provider_routes(&data_dir).unwrap();
    fs::write(data_dir.join("provider-auth.json"), b"not json").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("could not inspect OAuth credential status"));
    assert!(!stderr.contains("not json"));
    assert!(!stderr.contains("signed_in"));
}

#[test]
fn passive_cli_commands_do_not_read_openai_siwc_keychain() {
    let scratch = TempDir::new().unwrap();
    let data_dir = scratch.path().join("hull-data");
    hull_runtime::initialize_host_provider_routes(&data_dir).unwrap();
    fs::write(
        data_dir.join("provider-auth.json"),
        r#"{"version":1,"revision":0,"profiles":{"openai_siwc":{"provider":"openai","credential_ref":"opaque-test-reference"}}}"#,
    )
    .unwrap();

    for args in [
        &["status"][..],
        &["seats"][..],
        &["projects"][..],
        &["--help"][..],
        &["--version"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(args)
            .env("HULL_DATA_DIR", &data_dir)
            .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
            .env("HOME", scratch.path().join("home"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "hull {args:?} unexpectedly required OpenAI SIWC Keychain access: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let status = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "auth status should be metadata-only by default: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["providers"][0]["provider"], "openai");
    assert!(
        status["providers"][0]["credential_reference_configured"]
            .as_bool()
            .unwrap_or(false)
    );
    assert_eq!(
        status["providers"][0]["status_checked"].as_bool(),
        Some(false)
    );
    assert!(status["providers"][0]["signed_in"].is_null());

    let checked = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--check", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();
    assert!(!checked.status.success());
    assert!(
        String::from_utf8_lossy(&checked.stderr)
            .contains("could not inspect OAuth credential status")
    );
}

struct ReplyProvider(Arc<AtomicUsize>);

impl Provider for ReplyProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("CLI e2e response".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn route() -> Route {
    Route::new(
        RouteId::from("cli-test-route"),
        ProviderId::from("cli-test-provider"),
        "https://example.invalid",
        "cli-test-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

fn new_runtime(root: &Path, calls: &Arc<AtomicUsize>) -> Runtime {
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI test provider".into(),
            adapter: Arc::new(ReplyProvider(calls.clone())),
        }],
    )
    .unwrap()
}

struct HistoryProvider(Arc<Mutex<Vec<Vec<Message>>>>);

impl Provider for HistoryProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.lock().unwrap().push(request.messages().to_vec());
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("remembered answer".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn successive_queue_less_cli_sends_include_prior_chat_turns() {
    let directory = TempDir::new().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI history test provider".into(),
            adapter: Arc::new(HistoryProvider(requests.clone())),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "History test".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let seat_arg = seat.to_string();
    for text in ["first remembered question", "second question"] {
        let request = parse_args(&[
            "seat".into(),
            seat_arg.clone(),
            "send".into(),
            "--route".into(),
            "cli-test-route".into(),
            "--source".into(),
            "Cargo.toml".into(),
            text.into(),
            "--json".into(),
        ])
        .unwrap();
        cli::execute(
            &runtime,
            project,
            &directory.path().join("artifacts"),
            &request.command,
        )
        .await
        .unwrap();
    }

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let second = &requests[1];
    let texts = second
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| {
            if let ContentBlock::Text { text } = block {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let first_prompt = texts
        .iter()
        .position(|text| text.contains("first remembered question"))
        .unwrap();
    let prior_answer = texts
        .iter()
        .position(|text| text.contains("remembered answer"))
        .unwrap();
    let current_prompt = texts
        .iter()
        .position(|text| text.contains("second question"))
        .unwrap();
    assert!(first_prompt < prior_answer && prior_answer < current_prompt);
}

struct ToolSendProvider(AtomicUsize);

impl Provider for ToolSendProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_number = self.0.fetch_add(1, Ordering::SeqCst);
        let has_list_tool = request
            .tools()
            .iter()
            .any(|schema| schema.name == "project.list_dir");
        let saw_successful_tool_result = request.messages().iter().any(|message| {
            message.content().iter().any(|block| match block {
                ContentBlock::ToolResult(result) => matches!(
                    result.outcome(),
                    hull_core::ToolOutcome::Success { content }
                        if content.iter().any(|block| matches!(
                            block,
                            ContentBlock::Text { text } if text.contains("Cargo.toml")
                        ))
                ),
                _ => false,
            })
        });
        Box::pin(async move {
            if call_number == 0 {
                assert!(
                    has_list_tool,
                    "plain sends expose the registered project list tool"
                );
                let provider_call_id = ProviderCallId::new("plain-send-list-dir").unwrap();
                let arguments = serde_json::json!({"path": "."});
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.list_dir".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.list_dir".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                assert!(
                    saw_successful_tool_result,
                    "the final provider turn receives the successful directory listing"
                );
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta("directory listed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

fn tool_send_route() -> Route {
    Route::new(
        RouteId::from("cli-tool-send-route"),
        ProviderId::from("cli-tool-send-provider"),
        "https://example.invalid",
        "cli-tool-send-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    )
}

#[tokio::test]
async fn plain_seat_send_completes_a_project_tool_call() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(
        project_root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\n",
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let provider = Arc::new(ToolSendProvider(AtomicUsize::new(0)));
    let runtime = Runtime::new_with_tools(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![tool_send_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-tool-send-provider"),
            name: "CLI tool-send provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_list_dir(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Plain send tool call".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let command = parse_args(&[
        "seat".into(),
        seat_argument,
        "send".into(),
        "--route".into(),
        "cli-tool-send-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "List the project directory".into(),
        "--json".into(),
    ])
    .unwrap();
    let result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &command.command,
    )
    .await
    .unwrap();

    assert_eq!(result["completed"], true);
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_send_and_transcript_use_runtime_facade_and_survive_runtime_restart() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = new_runtime(directory.path(), &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "CLI acceptance".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .await
        .unwrap();

    let projects = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Projects,
    )
    .await
    .unwrap();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(projects["projects"][0]["id"], project.to_string());
    assert_eq!(projects["next_offset"], serde_json::Value::Null);

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let request = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();
    let blocked_option_cases = [
        vec!["--route", "cli-test-route"],
        vec!["--source", "Cargo.toml"],
        vec!["--effort", "low"],
        vec!["--max-output-tokens", "64"],
    ];
    for options in blocked_option_cases {
        let mut arguments = vec!["seat".into(), seat_argument.clone(), "send".into()];
        arguments.extend(options.into_iter().map(str::to_owned));
        arguments.extend(["Say hello".into(), "--json".into()]);
        let request = parse_args(&arguments).unwrap();
        let error = cli::execute(
            &runtime,
            project,
            &directory.path().join("artifacts"),
            &request.command,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("delivery is paused"));
        assert!(error.contains("no task was created"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            runtime
                .held_delivery_page(project, seat, None, 10)
                .await
                .unwrap()
                .records
                .is_empty(),
            "a blocked CLI send must not create a held delivery"
        );
    }

    let blocked_request = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();

    let blocked_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &blocked_request.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(blocked_error.contains("delivery is paused"));
    assert!(blocked_error.contains("no task was created"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let held_count_before_control_race = runtime
        .held_delivery_page(project, seat, None, 10)
        .await
        .unwrap()
        .records
        .len();
    assert_eq!(held_count_before_control_race, 0);

    let projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let seat_view = projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat has a known generation");
    };
    let ViewAvailability::Available(revision) = seat_view.delivery.control_revision else {
        panic!("new seat has a known control revision");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            generation,
            revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    // Model delivery becoming paused after CLI preflight but before the command's
    // transactional Generate admission. The admission must reject rather than
    // dispatching under the now-invalid automatic-delivery state.
    let automatic_projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let automatic_seat = automatic_projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(automatic_generation) = automatic_seat.generation else {
        panic!("seat generation is available after handback");
    };
    let ViewAvailability::Available(automatic_revision) = automatic_seat.delivery.control_revision
    else {
        panic!("seat control revision is available after handback");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            automatic_generation,
            automatic_revision,
            DeliveryPolicy::Paused,
        )
        .await
        .unwrap();
    let race_task = TaskId::new();
    let race_route_source = SourceRevision::new(
        ProjectRelativePath::new("Cargo.toml").unwrap(),
        ContentHash::sha256(b"cli acceptance route fixture"),
    );
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: race_task,
            title: "CLI control change race".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task: race_task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("cli-test-route"),
                route_source: race_route_source,
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "race must not dispatch".into(),
                    }],
                )],
                max_output_tokens: None,
                effort: None,
            })
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ControlBlocked
        ))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        runtime
            .held_delivery_page(project, seat, None, 10)
            .await
            .unwrap()
            .records
            .len(),
        held_count_before_control_race,
        "transactional rejection after preflight must not create a held record"
    );

    let paused_projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let paused_seat = paused_projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(paused_generation) = paused_seat.generation else {
        panic!("seat generation is available after pause");
    };
    let ViewAvailability::Available(paused_revision) = paused_seat.delivery.control_revision else {
        panic!("seat control revision is available after pause");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            paused_generation,
            paused_revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();
    let before_unavailable_route = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .next_cursor;
    let unavailable_route_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "Must not create an orphan assignment".into(),
        "--json".into(),
    ])
    .unwrap();
    let unavailable_route_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &unavailable_route_command.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(unavailable_route_error.contains("selected route is unavailable"));
    assert!(unavailable_route_error.contains("no task was created"));
    assert_eq!(
        runtime
            .events_after(project, before_unavailable_route)
            .await
            .unwrap()
            .events,
        Vec::new(),
        "an unavailable saved route must fail before task or queue-item creation"
    );

    let before_invalid_source = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .next_cursor;
    let invalid_source_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        format!("missing-route-source-{}.toml", CommandId::new()),
        "Must fail before assignment".into(),
        "--json".into(),
    ])
    .unwrap();
    let invalid_source_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &invalid_source_command.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(invalid_source_error.contains("read route source"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        runtime
            .events_after(project, before_invalid_source)
            .await
            .unwrap()
            .events,
        Vec::new(),
        "an unreadable explicit source must not record a task or assignment"
    );

    let send_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap();
    assert_eq!(send_result["held"], false);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let work_list = parse_args(&["work".into(), "list".into(), "--json".into()]).unwrap();
    let work_list_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &work_list.command,
    )
    .await
    .unwrap();
    let sent_task = send_result["task"].as_str().unwrap();
    assert!(
        work_list_result["works"]
            .as_array()
            .unwrap()
            .iter()
            .all(|work| work["task"] != sent_task),
        "plain seat sends must not appear in the work list"
    );
    let work_status = parse_args(&[
        "work".into(),
        "status".into(),
        sent_task.to_owned(),
        "--json".into(),
    ])
    .unwrap();
    let status_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &work_status.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(status_error.contains("work was not found in this project"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = new_runtime(directory.path(), &calls);
    let transcript = cli::execute(
        &reopened,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument.clone(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains("CLI e2e response")
    );

    let transcript_run: RunId = serde_json::from_value(transcript["run"].clone()).unwrap();
    let snapshot_cursor: EventCursor =
        serde_json::from_value(transcript["snapshot_cursor"].clone()).unwrap();
    let high_water_sequence = transcript["high_water_sequence"].as_u64().unwrap();
    let invalid_cursor = TranscriptCursor::new(
        project,
        transcript_run,
        Some(high_water_sequence + 1),
        high_water_sequence,
        snapshot_cursor,
    );
    let invalid_cursor_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "transcript".into(),
        "--cursor".into(),
        serde_json::to_string(&invalid_cursor).unwrap(),
    ])
    .unwrap();
    let invalid_cursor_result = cli::execute(
        &reopened,
        project,
        &directory.path().join("artifacts"),
        &invalid_cursor_command.command,
    )
    .await
    .unwrap();
    assert_eq!(
        invalid_cursor_result["partial_error"],
        "transcript_cursor_invalid"
    );
    assert!(invalid_cursor_result["restart_required"].as_bool().unwrap());
    assert_ne!(invalid_cursor_result["has_more"], true);
    assert!(!invalid_cursor_result["complete"].as_bool().unwrap());
    assert_eq!(
        invalid_cursor_result["next_cursor"],
        serde_json::Value::Null
    );
    assert_eq!(
        invalid_cursor_result["messages"]
            .as_array()
            .unwrap()
            .as_slice(),
        &[] as &[serde_json::Value]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn overflowed_transcript_cursor_requires_restart_without_losing_messages() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = new_runtime(directory.path(), &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Transcript cursor overflow".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let send = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();
    cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &send.command,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let transcript = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument.clone(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let run: RunId = serde_json::from_value(transcript["run"].clone()).unwrap();
    let snapshot_cursor: EventCursor =
        serde_json::from_value(transcript["snapshot_cursor"].clone()).unwrap();
    let overflow_cursor =
        TranscriptCursor::new(project, run, Some(u64::MAX), u64::MAX, snapshot_cursor);
    let overflow_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "transcript".into(),
        "--cursor".into(),
        serde_json::to_string(&overflow_cursor).unwrap(),
    ])
    .unwrap();
    let overflow_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &overflow_command.command,
    )
    .await
    .unwrap();

    assert_eq!(
        overflow_result["partial_error"],
        "transcript_cursor_invalid"
    );
    assert!(overflow_result["restart_required"].as_bool().unwrap());
    assert_eq!(overflow_result["next_cursor"], serde_json::Value::Null);
    assert_eq!(overflow_result["snapshot_cursor"], serde_json::Value::Null);
    assert_eq!(
        overflow_result["high_water_sequence"],
        serde_json::Value::Null
    );
    assert_eq!(overflow_result["messages"], serde_json::json!([]));

    let reread = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument,
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(reread["run"], transcript["run"]);
    assert_eq!(reread["messages"], transcript["messages"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
