use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn, with_usage},
};
use hull_store::Store;
use std::{fs, sync::Arc};

const PROVIDER_CALL_ID: &str = "provider-tool-01";
const FILE_PATH: &str = "notes/generated.txt";
const FILE_CONTENT: &str = "written through the public Runtime broker";

fn file_tool_provider() -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(vec![
        with_usage(
            tool_turn(
                PROVIDER_CALL_ID,
                "project.write_file",
                serde_json::json!({
                    "path": FILE_PATH,
                    "content": FILE_CONTENT,
                    "expected_hash": null
                }),
            ),
            5,
            3,
        ),
        text_turn("file write completed"),
    ]))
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
    assert_eq!(acceptance.provider.request_count(), 2);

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
    assert_eq!(provider.request_count(), 2);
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
    provider: Arc<ScriptedProvider>,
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
    let provider = file_tool_provider();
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
            root: std::env::temp_dir(),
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
