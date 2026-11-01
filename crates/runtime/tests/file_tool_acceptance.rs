#![allow(dead_code, unused_imports)]
use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const PROVIDER_CALL_ID: &str = "provider-tool-01";
const FILE_PATH: &str = "notes/generated.txt";
const FILE_CONTENT: &str = "written through the public Runtime broker";

#[derive(Default)]
struct ObservedTurn {
    schemas: Vec<String>,
    correlated_tool_result: bool,
}

struct FileToolProvider {
    calls: AtomicUsize,
    second_turn: Arc<Mutex<Option<ObservedTurn>>>,
}

impl Provider for FileToolProvider {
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
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        let schemas: Vec<String> = request
            .tools()
            .iter()
            .map(|schema| schema.name.clone())
            .collect();
        let turns = self.second_turn.clone();
        Box::pin(async move {
            if call_number == 0 {
                assert!(schemas.iter().any(|name| name == "project.write_file"));
                let provider_call_id = ProviderCallId::new(PROVIDER_CALL_ID).unwrap();
                let arguments = serde_json::json!({
                    "path": FILE_PATH,
                    "content": FILE_CONTENT,
                    "expected_hash": null
                });
                let fragment = serde_json::to_string(&arguments).unwrap();
                let events = vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.write_file".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.write_file".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 5,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            } else {
                let mut observed = ObservedTurn {
                    schemas,
                    correlated_tool_result: false,
                };
                let mut calls = Vec::new();
                let mut results = Vec::new();
                for message in request.messages() {
                    for block in message.content() {
                        match block {
                            ContentBlock::ToolCall(call) => calls.push(call),
                            ContentBlock::ToolResult(result) => results.push(result),
                            _ => {}
                        }
                    }
                }
                observed.correlated_tool_result = calls.iter().any(|call| {
                    call.provider_call_id()
                        .is_some_and(|id| id.as_str() == PROVIDER_CALL_ID)
                        && results.iter().any(|result| {
                            result.call_id() == call.id()
                                && matches!(
                                    result.outcome(),
                                    hull_core::ToolOutcome::Success { content }
                                        if content.iter().any(|block| matches!(
                                            block,
                                            ContentBlock::Text { text }
                                                if text.starts_with("installed notes/generated.txt ")
                                        ))
                                )
                        })
                });
                *turns.lock().unwrap() = Some(observed);
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("file write completed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

#[tokio::test]
async fn public_runtime_file_tool_persists_effect_and_result_and_replay_does_not_repeat_it() {
    let acceptance = setup_file_acceptance().await;
    let command = file_generate_command(&acceptance);
    let receipt = acceptance.runtime.submit(command).await.unwrap();
    assert!(receipt.last_cursor.is_some());

    assert_first_file_tool_effect(&acceptance);
    assert_file_effect_event_order(&acceptance.runtime, acceptance.project, acceptance.run).await;
    assert_persisted_file_tool_correlation(
        &acceptance.store_observer,
        &acceptance.artifacts,
        acceptance.project,
        acceptance.run,
    );

    fs::write(
        acceptance.project_root.join(FILE_PATH),
        "external edit after first execution",
    )
    .unwrap();
    let FileAcceptance {
        root,
        project_root,
        store_path,
        artifacts,
        project,
        runtime,
        store_observer,
        provider,
        task,
        owner,
        route_id,
        command_id,
        run,
        attempt,
        message_id,
    } = acceptance;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);
    let reopened = Runtime::new(
        Store::open(&store_path).unwrap(),
        artifacts,
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let replay = reopened
        .submit(file_generate_command_parts(FileCommandIdentity {
            project,
            task,
            owner,
            route: route_id,
            command_id,
            run,
            attempt,
            message_id,
        }))
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        fs::read_to_string(project_root.join(FILE_PATH)).unwrap(),
        "external edit after first execution"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(root);
}

struct FileAcceptance {
    root: tempfile::TempDir,
    project_root: std::path::PathBuf,
    store_path: std::path::PathBuf,
    artifacts: std::path::PathBuf,
    project: ProjectId,
    runtime: Runtime,
    store_observer: Store,
    provider: Arc<FileToolProvider>,
    task: TaskId,
    owner: SeatId,
    route_id: RouteId,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    message_id: MessageId,
}

async fn setup_file_acceptance() -> FileAcceptance {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let store_path = root.path().join("store.sqlite");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let provider = Arc::new(FileToolProvider {
        calls: AtomicUsize::new(0),
        second_turn: Arc::new(Mutex::new(None)),
    });
    let route_id = RouteId::from("qa-file-route");
    let provider_id = ProviderId::from("qa-scripted-provider");
    let route = file_route(&route_id, &provider_id);
    let artifacts = root.path().join("artifacts");
    let runtime = Runtime::new_with_tools(
        store.clone(),
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA scripted provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();

    let owner = SeatId::new();
    let task = TaskId::new();
    create_file_project_and_task(&runtime, project, task, owner).await;
    FileAcceptance {
        root,
        project_root,
        store_path,
        artifacts,
        project,
        runtime,
        store_observer,
        provider,
        task,
        owner,
        route_id,
        command_id: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        message_id: MessageId::new(),
    }
}

fn file_route(route_id: &RouteId, provider_id: &ProviderId) -> Route {
    Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "qa-model",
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

async fn create_file_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "F5a2 acceptance project".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "File tool owner".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "exercise public project file write".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
}

fn file_generate_command(acceptance: &FileAcceptance) -> RuntimeCommand {
    file_generate_command_parts(FileCommandIdentity {
        project: acceptance.project,
        task: acceptance.task,
        owner: acceptance.owner,
        route: acceptance.route_id.clone(),
        command_id: acceptance.command_id,
        run: acceptance.run,
        attempt: acceptance.attempt,
        message_id: acceptance.message_id,
    })
}

struct FileCommandIdentity {
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    route: RouteId,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    message_id: MessageId,
}

fn file_generate_command_parts(identity: FileCommandIdentity) -> RuntimeCommand {
    let FileCommandIdentity {
        project,
        task,
        owner,
        route,
        command_id,
        run,
        attempt,
        message_id,
    } = identity;
    RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route,
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"qa route revision"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "write the requested file".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    }
}

fn assert_first_file_tool_effect(acceptance: &FileAcceptance) {
    assert_eq!(
        fs::read_to_string(acceptance.project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT
    );
    assert_eq!(acceptance.provider.calls.load(Ordering::SeqCst), 2);
    let second_turn = acceptance
        .provider
        .second_turn
        .lock()
        .unwrap()
        .take()
        .unwrap();
    assert!(
        second_turn
            .schemas
            .iter()
            .any(|name| name == "project.write_file")
    );
    assert!(
        second_turn.correlated_tool_result,
        "next provider request must contain the correlated ToolResult"
    );
}

async fn assert_file_effect_event_order(runtime: &Runtime, project: ProjectId, run: RunId) {
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let position = |matches: &dyn Fn(&hull_core::DomainEvent) -> bool| {
        events
            .iter()
            .position(|event| matches(&event.event))
            .unwrap()
    };
    let proposal = position(&|event| {
        matches!(event,
        hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 1, .. }
            if *event_run == run)
    });
    let effect_intent = position(&|event| {
        matches!(event,
        hull_core::DomainEvent::EffectIntent { run: event_run, .. } if *event_run == run)
    });
    let file_write_intent =
        position(&|event| matches!(event, hull_core::DomainEvent::FileWriteIntent { .. }));
    let file_write_settled = position(&|event| {
        matches!(
            event,
            hull_core::DomainEvent::FileWriteSettled {
                status: hull_core::FileWriteStatus::Installed,
                ..
            }
        )
    });
    let effect_settled = position(&|event| {
        matches!(
            event,
            hull_core::DomainEvent::EffectSettled {
                outcome: hull_core::ToolOutcome::Success { .. },
                ..
            }
        )
    });
    let tool_result_commit = position(&|event| {
        matches!(event,
        hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 2, .. }
            if *event_run == run)
    });
    assert!(proposal < effect_intent);
    assert!(effect_intent < file_write_intent);
    assert!(file_write_intent < file_write_settled);
    assert!(file_write_settled < effect_settled);
    assert!(effect_settled < tool_result_commit);
}

fn assert_persisted_file_tool_correlation(
    store: &Store,
    artifacts: &std::path::Path,
    project: ProjectId,
    run: RunId,
) {
    let records = store.transcripts_for_run(run).unwrap();
    assert_eq!(records.len(), 4);
    let read_transcript = |sequence: usize| -> Message {
        serde_json::from_slice(
            &fs::read(artifacts.join(records[sequence].artifact.path.as_str())).unwrap(),
        )
        .unwrap()
    };
    let system_prompt = read_transcript(0);
    assert_eq!(system_prompt.role(), Role::System);
    assert!(system_prompt.content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.contains("Avoid irreversible harm outside the project")
                && text.contains("think twice before anything that cannot be undone")
    )));
    let persisted_proposal = read_transcript(1);
    let persisted_call = persisted_proposal
        .content()
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        persisted_call.provider_call_id().unwrap().as_str(),
        PROVIDER_CALL_ID
    );
    let events = store
        .events_after(project, EventCursor::ZERO, 10_000)
        .unwrap()
        .events;
    let effect_call = events
        .iter()
        .find_map(|event| match event.event {
            hull_core::DomainEvent::EffectIntent {
                run: event_run,
                effect,
                call,
                ..
            } if event_run == run => Some((effect, call)),
            _ => None,
        })
        .unwrap();
    let persisted_result = read_transcript(2);
    assert!(persisted_result.content().iter().any(|block| matches!(
        block,
        ContentBlock::ToolResult(result)
            if result.call_id() == persisted_call.id()
                && result.call_id() == effect_call.1
                && result.effect_id() == Some(effect_call.0)
                && matches!(result.outcome(), hull_core::ToolOutcome::Success { .. })
    )));
}
