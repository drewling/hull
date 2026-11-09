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
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const PROVIDER_CALL_ID: &str = "provider-tool-01";
const FILE_PATH: &str = "notes/generated.txt";
const FILE_CONTENT: &str = "written through the public Runtime broker";

struct FileToolProvider {
    calls: AtomicUsize,
}

impl Provider for FileToolProvider {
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
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if call_number == 0 {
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
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("file write completed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

#[tokio::test]
async fn public_runtime_file_tool_persists_effect_and_restart_does_not_repeat_it() {
    let acceptance = setup_file_acceptance().await;
    let command = file_generate_command(&acceptance);
    acceptance.runtime.submit(command).await.unwrap();

    assert_eq!(
        fs::read_to_string(acceptance.project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT,
    );
    let persisted_events = acceptance
        .store_observer
        .events_after(acceptance.project, EventCursor::ZERO, 1000)
        .unwrap()
        .events;
    let persisted_effect = persisted_events
        .iter()
        .find_map(|event| match &event.event {
            hull_core::DomainEvent::EffectIntent {
                run: event_run,
                effect,
                ..
            } if *event_run == acceptance.run => Some(*effect),
            _ => None,
        })
        .expect("file tool effect intent should be persisted");
    assert!(persisted_events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            effect,
            outcome: hull_core::ToolOutcome::Success { .. },
            ..
        } if *effect == persisted_effect
    )));
    assert_eq!(acceptance.provider.calls.load(Ordering::SeqCst), 2);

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
        route_id,
        ..
    } = acceptance;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);
    let provider_id = ProviderId::from("qa-scripted-provider");
    let reopened = Runtime::new_with_tools(
        Store::open(&store_path).unwrap(),
        artifacts,
        vec![file_route(&route_id, &provider_id)],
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
    reopened.reconcile_startup(project, 100).await.unwrap();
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
