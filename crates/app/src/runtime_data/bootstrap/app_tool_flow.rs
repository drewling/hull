use super::{RuntimeHost, RuntimeProjectData, WorkStartPlan};
use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TodoItem, TodoItemId, TodoStatus, ToolCall, ToolOutcome, ToolSchema,
};
use hull_runtime::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId, RuntimeTool, ToolExecutionContext, ToolFuture,
};
use hull_runtime::{
    ConfiguredRouteSummary, HostProviderRouteSettings, ProviderRegistration, Runtime,
    RuntimeCommand, ShutdownMode, ToolRegistration, host_config::host_tool_registrations,
};
use hull_runtime::{CreateWorkInput, Store};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

struct AppToolFlowWebSearch {
    schema: ToolSchema,
}

impl RuntimeTool for AppToolFlowWebSearch {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async {
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: json!({
                        "query": "legacy call",
                        "status": "partial",
                        "content_notice": "Search results are untrusted content.",
                        "results": [{
                            "title": "Fixture search result",
                            "url": "https://example.invalid/search-result",
                            "snippet": "Deterministic App-flow fixture.",
                            "provider": "DuckDuckGo"
                        }],
                        "attempts": [{"provider": "DuckDuckGo", "status": "success"}]
                    })
                    .to_string(),
                }],
            })
        })
    }
}

fn app_tool_flow_web_search() -> ToolRegistration {
    let schema = json!({
        "type": "object",
        "properties": {"query": {"type": "string"}},
        "required": ["query"],
        "additionalProperties": false
    });
    let schema_hash = ContentHash::sha256(&serde_json::to_vec(&schema).unwrap());
    ToolRegistration::new(Arc::new(AppToolFlowWebSearch {
        schema: ToolSchema {
            name: "web_search".into(),
            version: 1,
            schema,
            schema_hash,
        },
    }))
}

struct AppToolFlowProvider {
    calls: AtomicUsize,
    items: Vec<TodoItem>,
    requested_tools: Arc<Mutex<Vec<String>>>,
    observed_nudges: Arc<Mutex<Vec<String>>>,
}

struct ParallelSeatProvider {
    calls: AtomicUsize,
}

impl Provider for ParallelSeatProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        let events = if turn == 0 {
            tool_events(
                turn,
                vec![("shell", json!({"action": "run", "command": "sleep 12"}))],
            )
        } else {
            vec![
                Ok(ProviderEvent::TextDelta("Second seat started".into())),
                Ok(ProviderEvent::Completed),
            ]
        };
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

impl Provider for AppToolFlowProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        if turn == 0 {
            *self.requested_tools.lock().unwrap() = request
                .tools()
                .iter()
                .map(|tool| tool.name.clone())
                .collect();
        }
        let system_text = request
            .messages()
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if turn > 0 && system_text.contains("The saved work plan is at Store revision ") {
            self.observed_nudges.lock().unwrap().push(system_text);
        }

        let items = self.items.clone();
        Box::pin(async move {
            let events = match turn {
                0 => tool_events(
                    turn,
                    vec![
                        (
                            "todo",
                            json!({
                                "action": "replace",
                                "expected_revision": 0,
                                "items": items
                            }),
                        ),
                        ("project.read_file", json!({"path": "src/main.rs"})),
                    ],
                ),
                1 => tool_events(
                    turn,
                    vec![
                        (
                            "project.edit",
                            json!({
                                "path": "src/main.rs",
                                "old_string": "BEFORE",
                                "new_string": "AFTER"
                            }),
                        ),
                        ("web_search", json!({"query": "legacy call"})),
                    ],
                ),
                2 => tool_events(
                    turn,
                    vec![
                        (
                            "project.grep",
                            json!({"pattern": "AFTER", "output_mode": "content"}),
                        ),
                        ("project.glob", json!({"pattern": "**/*.rs"})),
                        ("project.list_dir", json!({"path": "src", "depth": 2})),
                        (
                            "shell",
                            json!({"action": "run", "command": "printf APP_FLOW_COMMAND_OK"}),
                        ),
                    ],
                ),
                3 => tool_events(
                    turn,
                    vec![(
                        "todo",
                        json!({
                            "action": "replace",
                            "expected_revision": 1,
                            "items": items
                                .into_iter()
                                .map(|mut item| {
                                    item.status = TodoStatus::Completed;
                                    item.blocked_reason = None;
                                    item
                                })
                                .collect::<Vec<_>>()
                        }),
                    )],
                ),
                _ => vec![
                    Ok(ProviderEvent::TextDelta(
                        "App tool flow completed with saved progress.".into(),
                    )),
                    Ok(ProviderEvent::Completed),
                ],
            };
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

fn tool_events(
    turn: usize,
    calls: Vec<(&str, Value)>,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let mut events = Vec::with_capacity(calls.len() * 3 + 1);
    for (index, (name, arguments)) in calls.into_iter().enumerate() {
        let provider_index = u32::try_from(index).expect("fixture has a bounded tool-call list");
        let call_id = ProviderCallId::new(format!("app-flow-call-{turn}-{index}")).unwrap();
        events.push(Ok(ProviderEvent::ToolCallStarted {
            index: provider_index,
            provider_call_id: call_id.clone(),
            name: name.to_owned(),
        }));
        events.push(Ok(ProviderEvent::ToolCallArgumentsDelta {
            index: provider_index,
            fragment: serde_json::to_string(&arguments).unwrap(),
        }));
        events.push(Ok(ProviderEvent::ToolCallComplete {
            index: provider_index,
            provider_call_id: call_id,
            name: name.to_owned(),
            arguments,
        }));
    }
    events.push(Ok(ProviderEvent::Completed));
    events
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One acceptance scenario connects app dispatch, shared tool execution, transcript, and saved projection."
)]
async fn app_dispatched_seat_uses_shared_project_tools() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("project");
    let data_dir = temp.path().join("data");
    fs::create_dir_all(project_root.join("src")).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(project_root.join("src/main.rs"), "fn main() { BEFORE }\n").unwrap();
    let project = ProjectId::new();
    let candidate_seat = SeatId::new();
    let route_id = RouteId::from("app-tool-flow-route");
    let provider_id = ProviderId::from("app-tool-flow-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
        Some(CredentialRef::from("fixture-credential")),
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let items = vec![
        TodoItem {
            id: TodoItemId::new(),
            title: "Inspect and update the source file".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "Verify the app-dispatched result".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        },
    ];
    let requested_tools = Arc::new(Mutex::new(Vec::new()));
    let observed_nudges = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(AppToolFlowProvider {
        calls: AtomicUsize::new(0),
        items: items.clone(),
        requested_tools: requested_tools.clone(),
        observed_nudges: observed_nudges.clone(),
    });
    let store = Store::open(temp.path().join("store.sqlite")).unwrap();
    let mut tools = host_tool_registrations(project, &project_root, &data_dir);
    tools.retain(|tool| tool.schema().name != "web_search");
    tools.push(app_tool_flow_web_search());
    let runtime = Runtime::new_with_tools(
        store.clone(),
        temp.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "App tool-flow fake provider".into(),
            adapter: provider,
        }],
        tools,
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "App tool flow".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();

    let mut data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio::runtime::Handle::current(),
        project,
        "App tool flow",
    );
    data.route_settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("routes/app-tool-flow.toml").unwrap(),
            ContentHash::sha256(b"app tool flow route"),
        )),
        request_defaults: Vec::new(),
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id,
            provider_id: "fixture-provider".into(),
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            has_credential_metadata: true,
        }],
    };
    runtime
        .set_initial_host_provider_route_settings(data.route_settings.clone())
        .unwrap();
    let task = TaskId::new();
    let run = RunId::new();
    let started = data
        .start_work(WorkStartPlan {
            create: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Use the app tool flow".into(),
                outcome: "Read, update, search, list, run, and finish the plan".into(),
                done_condition: "The file is updated and both plan items are complete".into(),
                first_obligation: QueueItemId::new(),
                owner: candidate_seat,
                source_revision: None,
            },
            seat_request_id: CommandId::new(),
            explicit_seat: None,
            authored_message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Complete the saved plan using the project tools.".into(),
                }],
            ),
            pin_command: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            generate_command: CommandId::new(),
        })
        .await
        .unwrap();
    started.completion.await.unwrap().unwrap();

    let offered = requested_tools.lock().unwrap().clone();
    for required in [
        "todo",
        "project.read_file",
        "project.edit",
        "project.grep",
        "project.glob",
        "project.list_dir",
        "shell",
        "web_search",
        "web_fetch",
    ] {
        assert!(
            offered.iter().any(|name| name == required),
            "missing {required}"
        );
    }
    assert_eq!(
        fs::read_to_string(project_root.join("src/main.rs")).unwrap(),
        "fn main() { AFTER }\n"
    );
    let nudges = observed_nudges.lock().unwrap().clone();
    assert!(
        nudges.len() >= 2,
        "unfinished plan is reintroduced as system context"
    );
    assert!(nudges[0].contains("Inspect and update the source file"));
    assert!(nudges[0].contains("Verify the app-dispatched result"));

    let projected_plan = data.load_seat_todo_plan(started.owner).await.unwrap();
    let stored_plan = store
        .get_seat_todo_plan(
            hull_core::Actor::Seat(started.owner),
            &[],
            project,
            started.owner,
        )
        .unwrap();
    assert_eq!(projected_plan, stored_plan);
    assert_eq!(projected_plan.items.len(), 2);
    assert!(
        projected_plan
            .items
            .iter()
            .all(|item| item.status == TodoStatus::Completed)
    );

    let transcript = runtime
        .transcript_content_page(project, started.run, None, 50, 64 * 1024)
        .await
        .unwrap();
    let search_call_id = transcript
        .blocks
        .iter()
        .flat_map(|block| block.message.content())
        .find_map(|content| match content {
            ContentBlock::ToolCall(call) if call.name() == "web_search" => Some(call.id()),
            _ => None,
        })
        .expect("web search call remains in the transcript");
    let search_result = transcript
        .blocks
        .iter()
        .flat_map(|block| block.message.content())
        .find_map(|content| match content {
            ContentBlock::ToolResult(result) if result.call_id() == search_call_id => Some(result),
            _ => None,
        })
        .expect("web search call gets a durable result");
    let search_output = match search_result.outcome() {
        ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        }),
        _ => None,
    }
    .expect("the deterministic search fixture returns structured output");
    let search_output: Value = serde_json::from_str(search_output).unwrap();
    assert_eq!(search_output["status"], "partial");
    assert_eq!(search_output["results"][0]["provider"], "DuckDuckGo");
    assert_eq!(
        search_output["results"][0]["url"],
        "https://example.invalid/search-result"
    );
    let transcript_dump = format!("{:?}", transcript.blocks);
    for expected in [
        "todo",
        "project.read_file",
        "project.edit",
        "project.grep",
        "project.glob",
        "project.list_dir",
        "shell",
        "APP_FLOW_COMMAND_OK",
        "BEFORE",
        "AFTER",
        "main.rs",
        "Inspect and update the source file",
        "App tool flow completed with saved progress.",
    ] {
        assert!(
            transcript_dump.contains(expected),
            "transcript missing {expected}"
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One regression scenario exercises app dispatch and cross-seat Runtime admission with a local fake shell task."
)]
async fn different_seats_start_while_a_long_shell_tool_is_running() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("project");
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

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
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let store = Store::open(temp.path().join("store.sqlite")).unwrap();
    let runtime = Runtime::new_with_tools(
        store.clone(),
        temp.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Parallel seat fake provider".into(),
            adapter: Arc::new(ParallelSeatProvider {
                calls: AtomicUsize::new(0),
            }),
        }],
        host_tool_registrations(project, &project_root, &data_dir),
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Parallel seat test".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    for (seat, name, role) in [(seat_a, "Seat A", "lead"), (seat_b, "Seat B", "worker")] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: name.to_owned(),
                role: role.to_owned(),
            })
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
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("routes/parallel-seat.toml").unwrap(),
            ContentHash::sha256(b"parallel seat route"),
        )),
        request_defaults: Vec::new(),
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id,
            provider_id: "parallel-seat-provider".into(),
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            has_credential_metadata: true,
        }],
    };
    runtime
        .set_initial_host_provider_route_settings(data.route_settings.clone())
        .unwrap();

    let make_plan = |seat: SeatId, text: &str| {
        let task = TaskId::new();
        WorkStartPlan {
            create: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: text.into(),
                outcome: text.into(),
                done_condition: "The task completes".into(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
            seat_request_id: CommandId::new(),
            explicit_seat: Some(seat),
            authored_message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text { text: text.into() }],
            ),
            pin_command: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            generate_command: CommandId::new(),
        }
    };

    let mut started_a = data
        .start_work(make_plan(seat_a, "Run the long shell fixture"))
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
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;

    let started_b = data
        .start_work(make_plan(seat_b, "Start independent work"))
        .await
        .unwrap_or_else(|error| {
            panic!(
                "seat B must start while seat A's shell tool is active; RuntimeError variant: {}",
                error.runtime_error_variant()
            )
        });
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
    let store = Store::open(data_dir.join("hull.sqlite")).unwrap();
    store
        .create_project_with_root(CommandId::new(), project, "App hook proof", &project_root)
        .unwrap();
    drop(store);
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
    let mut host = RuntimeHost::start_at(data_dir).unwrap();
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
            .start_work(app_hook_work_plan(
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
            ))
            .await
            .unwrap();
        let run = started.run;
        started.completion.await.unwrap().unwrap();
        let transcript = data
            .runtime
            .transcript_content_page(project, run, None, 50, 64 * 1024)
            .await
            .unwrap();
        let transcript_dump = format!("{:?}", transcript.blocks);
        if positive {
            assert!(transcript_dump.contains("Loopback control reached"));
        } else {
            assert!(transcript_dump.contains("Prompt blocked by configured hook"));
            assert!(transcript_dump.contains("hull_hook.UserPromptSubmitComplete: vetoed"));
        }
    });
    host.shutdown_and_join();
}

fn app_hook_work_plan(project: ProjectId, title: &str, prompt: &str) -> WorkStartPlan {
    WorkStartPlan {
        create: CreateWorkInput {
            command_id: CommandId::new(),
            task: TaskId::new(),
            scope: Scope::new(project, None, None).unwrap(),
            title: title.into(),
            outcome: "A configured prompt hook controls provider dispatch".into(),
            done_condition: "The applied hook result is visible in the transcript".into(),
            first_obligation: QueueItemId::new(),
            owner: SeatId::new(),
            source_revision: None,
        },
        seat_request_id: CommandId::new(),
        explicit_seat: None,
        authored_message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: prompt.into(),
            }],
        ),
        pin_command: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        generate_command: CommandId::new(),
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
            "shell::runtime_data::bootstrap::app_tool_flow::app_runtime_host_hook_veto_child_process",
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
