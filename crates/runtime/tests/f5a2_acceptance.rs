use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ToolRegistration};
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
                        cache_read: 0,
                        cache_write: 0,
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
    let provider_observer = provider.clone();
    let route_id = RouteId::from("qa-file-route");
    let provider_id = ProviderId::from("qa-scripted-provider");
    let route = Route::new(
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
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
    );
    let runtime = Runtime::new_with_tools(
        store,
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA scripted provider".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();

    let owner = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "F5a2 acceptance project".into(),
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

    let command_id = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let message_id = MessageId::new();
    let command = || RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope: scope.clone(),
        owner,
        route: route_id.clone(),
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
        max_output_tokens: Some(64),
    };

    let receipt = runtime.submit(command()).await.unwrap();
    assert!(receipt.last_cursor.is_some());
    assert_eq!(
        fs::read_to_string(project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT
    );
    assert_eq!(provider_observer.calls.load(Ordering::SeqCst), 2);
    let second_turn = provider_observer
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
        "the next provider request must include the ToolResult linked to the original internal ToolCallId and provider ID"
    );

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
    let proposal = position(
        &|event| matches!(event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 1, .. } if *event_run == run),
    );
    let effect_intent = position(
        &|event| matches!(event, hull_core::DomainEvent::EffectIntent { run: event_run, .. } if *event_run == run),
    );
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
    let tool_result_commit = position(
        &|event| matches!(event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 2, .. } if *event_run == run),
    );
    assert!(proposal < effect_intent);
    assert!(effect_intent < file_write_intent);
    assert!(file_write_intent < file_write_settled);
    assert!(file_write_settled < effect_settled);
    assert!(effect_settled < tool_result_commit);

    let transcript_records = store_observer.transcripts_for_run(run).unwrap();
    assert_eq!(transcript_records.len(), 3);
    let read_transcript = |sequence: usize| -> Message {
        let record = &transcript_records[sequence];
        serde_json::from_slice(
            &fs::read(
                root.path()
                    .join("artifacts")
                    .join(record.artifact.path.as_str()),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let persisted_proposal = read_transcript(0);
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
    let persisted_result = read_transcript(1);
    assert!(persisted_result.content().iter().any(|block| matches!(
        block,
        ContentBlock::ToolResult(result)
            if result.call_id() == persisted_call.id()
                && result.call_id() == effect_call.1
                && result.effect_id() == effect_call.0
                && matches!(result.outcome(), hull_core::ToolOutcome::Success { .. })
    )));

    // A changed on-disk value makes accidental re-execution observable across a real Store reopen.
    fs::write(
        project_root.join(FILE_PATH),
        "external edit after first execution",
    )
    .unwrap();
    drop(runtime);
    drop(store_observer);
    let reopened_store = Store::open(&store_path).unwrap();
    let reopened = Runtime::new(
        reopened_store,
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let replay = reopened.submit(command()).await.unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(provider_observer.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        fs::read_to_string(project_root.join(FILE_PATH)).unwrap(),
        "external edit after first execution"
    );
}
