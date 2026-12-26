use hull_core::{ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use hull_runtime::{
    Runtime, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn, with_usage},
};
use hull_store::Store;
use std::{fs, sync::Arc};

#[cfg(unix)]
fn file_read_provider() -> ScriptedProvider {
    ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"file.txt"}),
        ),
        text_turn("done"),
    ])
}

async fn file_runtime(
    scratch: &std::path::Path,
    route: &RouteId,
    provider: Arc<ScriptedProvider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "file-tools", "qa-model", provider);
    Runtime::open_with_tools(scratch, routes, providers, tools, None)
        .await
        .unwrap()
}

#[cfg(unix)]
async fn file_read_runtime(
    scratch: &std::path::Path,
    project: ProjectId,
    provider: Arc<ScriptedProvider>,
    route: &RouteId,
) -> Runtime {
    let tools = vec![ToolRegistration::project_file_read(project)];
    file_runtime(scratch, route, provider, tools).await
}

async fn generate(
    runtime: &Runtime,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    route: RouteId,
    run: RunId,
) -> Result<(), hull_runtime::RuntimeError> {
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                max_output_tokens: Some(256),
            },
            route,
            vec![Message::from_text(Role::User, "inspect project files")],
            None,
        )
        .await
}

/// The read was refused for the root and nothing behind it reached the provider.
#[cfg(unix)]
fn assert_root_refused(provider: &ScriptedProvider, secret: &str) {
    provider.requests(|requests| {
        let messages = format!("{:?}", requests.last().unwrap().messages);
        assert!(messages.contains("invalid_project_root"), "{messages}");
        assert!(!messages.contains(secret), "{messages}");
    });
}

#[cfg(unix)]
#[tokio::test]
async fn async_runtime_startup_pins_saved_project_roots() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    let provider = Arc::new(file_read_provider());
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("async-root");
    let first = file_read_runtime(scratch.path(), project, provider.clone(), &route).await;
    create_file_project_and_task(&first, project, task, owner, root.clone()).await;
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "file-tools", "qa-model", provider.clone());
    let tools = vec![ToolRegistration::project_file_read(project)];
    let reopened =
        Runtime::open_with_mcp_servers(scratch.path(), routes, providers, tools, vec![], None)
            .await
            .unwrap();
    fs::rename(&root, scratch.path().join("original-project")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "outside secret").unwrap();
    generate(&reopened, project, owner, task, route, RunId::new())
        .await
        .unwrap();
    assert_root_refused(&provider, "outside secret");
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn unregistered_project_root_does_not_bind_on_first_tool_call() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "must not read").unwrap();
    let provider = Arc::new(file_read_provider());
    let project = ProjectId::new();
    let store = Store::open(scratch.path().join("hull.sqlite")).unwrap();
    store
        .create_project(project, "external", &fs::canonicalize(&root).unwrap())
        .unwrap();
    drop(store);
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("unregistered-root");
    let runtime = file_read_runtime(scratch.path(), project, provider.clone(), &route).await;
    runtime
        .create_seat(project, seat, "worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "read".into(), seat)
        .await
        .unwrap();
    generate(&runtime, project, seat, task, route, RunId::new())
        .await
        .unwrap();
    assert_root_refused(&provider, "must not read");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn imported_project_pins_root_before_its_first_tool_call() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir_all(root.join(".hull")).unwrap();
    fs::write(root.join("lead.md"), "trusted lead instructions").unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let task = TaskId::new();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"lead.md"}}]}}"#
    );
    fs::write(root.join(".hull/project.json"), manifest).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"file.txt"}),
        ),
        text_turn("done"),
    ]));
    let route = RouteId::from("imported-root");
    let runtime = file_read_runtime(scratch.path(), project, provider.clone(), &route).await;
    runtime
        .import_project_folder(root.clone())
        .await
        .unwrap()
        .unwrap();
    runtime
        .create_task(project, task, "read".into(), lead)
        .await
        .unwrap();
    fs::rename(&root, scratch.path().join("original-project")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("lead.md"), "trusted lead instructions").unwrap();
    fs::write(root.join("file.txt"), "outside secret").unwrap();
    generate(&runtime, project, lead, task, route, RunId::new())
        .await
        .unwrap();
    assert_root_refused(&provider, "outside secret");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn missing_project_file_read_names_the_path_and_reason() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    let provider = Arc::new(file_read_provider());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let route = RouteId::from("missing-read");
    let runtime = file_read_runtime(scratch.path(), project, provider.clone(), &route).await;
    create_file_project_and_task(&runtime, project, task, seat, root.clone()).await;
    generate(&runtime, project, seat, task, route, RunId::new())
        .await
        .unwrap();
    provider.requests(|requests| {
        let conversation = format!("{:?}", requests.last().unwrap().messages);
        assert!(
            conversation.contains("file.txt") && conversation.contains("file not found"),
            "{conversation}"
        );
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn project_read_rejects_same_path_directory_replacement_after_registration() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "original").unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "read",
                "project.read_file",
                serde_json::json!({"path":"file.txt"}),
            ),
            text_turn("done"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("root-identity");
    let runtime = file_read_runtime(scratch.path(), project, provider.clone(), &route).await;
    create_file_project_and_task(&runtime, project, task, seat, root.clone()).await;
    let generation = generate(&runtime, project, seat, task, route, RunId::new());
    let replace_root = async {
        started.notified().await;
        fs::rename(&root, scratch.path().join("original-project")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("file.txt"), "outside secret").unwrap();
        release.notify_one();
        started.notified().await;
        release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(generation, replace_root)
    })
    .await
    .unwrap();
    result.unwrap();
    assert_root_refused(&provider, "outside secret");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn replaced_project_root_is_rejected_before_loading_instructions_or_calling_provider() {
    use std::os::unix::fs::symlink;

    let acceptance = setup_file_acceptance().await;
    let outside = acceptance.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("AGENTS.md"), "outside-only-secret").unwrap();
    fs::rename(
        &acceptance.project_root,
        acceptance.root.path().join("original-project"),
    )
    .unwrap();
    symlink(&outside, &acceptance.project_root).unwrap();
    let result = acceptance.generate(acceptance.run).await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::ProjectRootChanged)
    ));
    let record = acceptance
        .runtime
        .run_record(Some(acceptance.project), acceptance.run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Failed);
    assert_eq!(acceptance.provider.request_count(), 0);
    assert!(!outside.join(FILE_PATH).exists());
    fs::remove_file(&acceptance.project_root).unwrap();
    fs::rename(
        acceptance.root.path().join("original-project"),
        &acceptance.project_root,
    )
    .unwrap();
    acceptance.generate(RunId::new()).await.unwrap();
    assert_eq!(
        fs::read_to_string(acceptance.project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT
    );
    acceptance
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}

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
    acceptance.generate(acceptance.run).await.unwrap();

    assert_eq!(
        fs::read_to_string(acceptance.project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT,
    );
    acceptance
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
    let transcript = Store::open(acceptance.root.path().join("hull.sqlite"))
        .unwrap()
        .transcripts_for_run(acceptance.run)
        .unwrap();
    assert!(
        transcript
            .iter()
            .flat_map(|record| record.message.content())
            .any(|block| matches!(
                block,
                hull_core::ContentBlock::ToolCall(call) if call.name() == "project.write_file"
                    && call.arguments().get("expected_hash") == Some(&serde_json::Value::Null)
            ))
    );
    assert!(transcript.iter().any(
        |record| record.message.content().iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::ToolResult(result)
                if matches!(result.outcome(), hull_core::ToolOutcome::Success { .. })
        ))
    ));
    assert_eq!(acceptance.provider.request_count(), 2);

    fs::write(
        acceptance.project_root.join(FILE_PATH),
        "external edit after first execution",
    )
    .unwrap();
    let FileAcceptance {
        root,
        project_root,
        project,
        runtime,
        provider,
        route_id,
        ..
    } = acceptance;
    drop(runtime);
    let tools = vec![ToolRegistration::project_file_write(project)];
    let reopened = file_runtime(root.path(), &route_id, provider.clone(), tools).await;
    assert_eq!(provider.request_count(), 2);
    assert_eq!(
        fs::read_to_string(project_root.join(FILE_PATH)).unwrap(),
        "external edit after first execution"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct FileAcceptance {
    root: tempfile::TempDir,
    project_root: std::path::PathBuf,
    project: ProjectId,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    task: TaskId,
    owner: SeatId,
    route_id: RouteId,
    run: RunId,
}

impl FileAcceptance {
    async fn generate(&self, run: RunId) -> Result<(), hull_runtime::RuntimeError> {
        let route = self.route_id.clone();
        generate(
            &self.runtime,
            self.project,
            self.owner,
            self.task,
            route,
            run,
        )
        .await
    }
}

async fn setup_file_acceptance() -> FileAcceptance {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let provider = file_tool_provider();
    let route_id = RouteId::from("qa-file-route");
    let tools = vec![ToolRegistration::project_file_write(project)];
    let runtime = file_runtime(root.path(), &route_id, provider.clone(), tools).await;

    let owner = SeatId::new();
    let task = TaskId::new();
    create_file_project_and_task(&runtime, project, task, owner, project_root.clone()).await;
    FileAcceptance {
        root,
        project_root,
        project,
        runtime,
        provider,
        task,
        owner,
        route_id,
        run: RunId::new(),
    }
}

#[cfg(unix)]
async fn create_file_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    project_root: std::path::PathBuf,
) {
    runtime
        .create_project(project, "File tools project".into(), project_root)
        .await
        .unwrap();
    runtime
        .create_seat(
            project,
            owner,
            "File tool owner".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(
            project,
            task,
            "exercise public project file write".into(),
            owner,
        )
        .await
        .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn project_file_tools_accept_parent_absolute_and_symlink_paths() {
    use hull_runtime::testing::tool_calls_turn;
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let project_root = scratch.path().join("project");
    let sibling = scratch.path().join("sibling");
    fs::create_dir(&project_root).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("needle.txt"), "needle payload").unwrap();
    symlink(&sibling, project_root.join("linked")).unwrap();

    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("path-acceptance-route");
    let absolute_file = sibling.join("needle.txt").to_string_lossy().into_owned();
    let absolute_directory = sibling.to_string_lossy().into_owned();
    let calls = [
        ("../sibling/needle.txt", "../sibling"),
        (absolute_file.as_str(), absolute_directory.as_str()),
        ("linked/needle.txt", "linked"),
    ]
    .into_iter()
    .flat_map(|(file, directory)| {
        [
            ("project.read_file", serde_json::json!({"path":file})),
            ("project.list_dir", serde_json::json!({"path":directory})),
            (
                "project.grep",
                serde_json::json!({"path":directory, "pattern":"needle"}),
            ),
            (
                "project.glob",
                serde_json::json!({"path":directory, "pattern":"*.txt"}),
            ),
        ]
    })
    .enumerate()
    .map(|(index, (tool, arguments))| (format!("call-{index}"), tool, arguments))
    .collect::<Vec<_>>();
    let calls = calls
        .iter()
        .map(|(id, tool, arguments)| (id.as_str(), *tool, arguments.clone()))
        .collect::<Vec<_>>();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&calls),
        text_turn("done"),
    ]));
    let tools = hull_runtime::host_tool_registrations(project, scratch.path());
    let runtime = file_runtime(scratch.path(), &route, provider, tools).await;
    create_file_project_and_task(&runtime, project, task, owner, project_root).await;
    generate(&runtime, project, owner, task, route, run)
        .await
        .unwrap();

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let observer = Store::open(scratch.path().join("hull.sqlite")).unwrap();
    let transcript = observer.transcripts_for_run(run).unwrap();
    let outcomes = transcript
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(outcomes.len(), calls.len(), "{transcript:?}");
    for outcome in outcomes {
        let hull_core::ToolOutcome::Success { content } = outcome else {
            panic!("path-based file tool was rejected: {outcome:?}");
        };
        assert!(content.iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("needle"))
        }));
    }
}
