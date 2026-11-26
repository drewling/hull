use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn, with_usage},
};
use hull_store::Store;
use std::{fs, sync::Arc};

#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise a real read, project-root replacement, and subsequent authorized edit in one run."
)]
async fn explicit_target_absolute_edit_keeps_read_receipt_after_project_root_replacement() {
    use std::os::unix::fs::symlink;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let file = outside.join("brief.txt");
    fs::write(&file, "original").unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("read", "project.read_file", serde_json::json!({"project_id":project,"path":file})),
        tool_turn("edit", "project.edit", serde_json::json!({"project_id":project,"path":file,"old_string":"original","new_string":"updated"})),
        text_turn("done"),
    ]).with_gate(started.clone(), release.clone()));
    let route = RouteId::from("root-edit");
    let provider_id = ProviderId::from("root-edit");
    let runtime = Runtime::new_with_tools(
        Store::open(scratch.path().join("store.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![
            ToolRegistration::project_file_read(project, &root),
            ToolRegistration::project_edit(project, &root),
        ],
        None,
    )
    .unwrap();
    create_file_project_and_task(&runtime, project, task, owner, root.clone()).await;
    let generation = runtime.generate(
        owner,
        hull_runtime::SeatMessageExecution {
            run: RunId::new(),
            work: Some((Scope::of_project(project), task)),
            route,
            max_output_tokens: Some(128),
        },
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Read and edit".into(),
            }],
        )],
        None,
    );
    let replace_root = async {
        started.notified().await;
        release.notify_one();
        started.notified().await;
        fs::rename(&root, scratch.path().join("original-project")).unwrap();
        symlink(&outside, &root).unwrap();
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
    assert_eq!(fs::read_to_string(file).unwrap(), "updated");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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

#[cfg(unix)]
fn file_read_runtime(
    scratch: &std::path::Path,
    project: ProjectId,
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
    route: &RouteId,
) -> Runtime {
    let provider_id = ProviderId::from("root-read-provider");
    Runtime::new_with_tools(
        Store::open(scratch.join("store.sqlite")).unwrap(),
        scratch.join("artifacts"),
        vec![file_route(route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_file_read(project, root)],
        None,
    )
    .unwrap()
}

#[cfg(unix)]
async fn generate_project_read(
    runtime: &Runtime,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    route: RouteId,
) -> Result<(), hull_runtime::RuntimeError> {
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "read file".into(),
                }],
            )],
            None,
        )
        .await
}

#[cfg(unix)]
#[tokio::test]
async fn reopened_runtime_pins_saved_root_before_its_first_read() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "trusted").unwrap();
    let provider = Arc::new(file_read_provider());
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("reopen-root");
    let open_runtime =
        || file_read_runtime(scratch.path(), project, &root, provider.clone(), &route);
    let first = open_runtime();
    create_file_project_and_task(&first, project, task, owner, root.clone()).await;
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);
    let reopened = open_runtime();
    reopened.pin_project_roots().await.unwrap();
    fs::rename(&root, scratch.path().join("original-project")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "outside secret").unwrap();
    generate_project_read(&reopened, project, owner, task, route)
        .await
        .unwrap();
    provider.requests(|requests| {
        let messages = format!("{:?}", requests.last().unwrap().messages);
        assert!(messages.contains("invalid_project_root"), "{messages}");
        assert!(!messages.contains("outside secret"));
    });
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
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
    let first = file_read_runtime(scratch.path(), project, &root, provider.clone(), &route);
    create_file_project_and_task(&first, project, task, owner, root.clone()).await;
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);
    let provider_id = ProviderId::from("root-read-provider");
    let reopened = Runtime::new_with_mcp_servers(
        Store::open(scratch.path().join("store.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_file_read(project, &root)],
        vec![],
        None,
    )
    .await
    .unwrap();
    fs::rename(&root, scratch.path().join("original-project")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.txt"), "outside secret").unwrap();
    generate_project_read(&reopened, project, owner, task, route)
        .await
        .unwrap();
    provider.requests(|requests| {
        let messages = format!("{:?}", requests.last().unwrap().messages);
        assert!(messages.contains("invalid_project_root"), "{messages}");
        assert!(!messages.contains("outside secret"));
    });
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
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("unregistered-root");
    let provider_id = ProviderId::from("unregistered-root");
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_file_read(project, &root)],
        None,
    )
    .unwrap();
    observer
        .create_project(project, "external", &fs::canonicalize(&root).unwrap())
        .unwrap();
    runtime
        .create_seat(project, seat, "worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "read".into(), seat)
        .await
        .unwrap();
    generate_project_read(&runtime, project, seat, task, route)
        .await
        .unwrap();
    provider.requests(|requests| {
        let messages = format!("{:?}", requests.last().unwrap().messages);
        assert!(messages.contains("invalid_project_root"), "{messages}");
        assert!(!messages.contains("must not read"));
    });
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
    let runtime = file_read_runtime(scratch.path(), project, &root, provider.clone(), &route);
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
    generate_project_read(&runtime, project, lead, task, route)
        .await
        .unwrap();
    provider.requests(|requests| {
        let messages = format!("{:?}", requests.last().unwrap().messages);
        assert!(messages.contains("invalid_project_root"), "{messages}");
        assert!(!messages.contains("outside secret"));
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
    let runtime = file_read_runtime(scratch.path(), project, &root, provider.clone(), &route);
    create_file_project_and_task(&runtime, project, task, seat, root.clone()).await;
    let generation = generate_project_read(&runtime, project, seat, task, route);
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
    provider.requests(|requests| {
        let conversation = format!("{:?}", requests.last().unwrap().messages);
        assert!(
            conversation.contains("invalid_project_root"),
            "{conversation}"
        );
        assert!(!conversation.contains("outside secret"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise every project filesystem tool through one replaced-root turn."
)]
async fn default_file_tools_accept_absolute_paths_after_project_root_replacement() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "outside-only-secret").unwrap();
    let write_path = outside.join("write.txt").to_string_lossy().into_owned();
    let patch_path = outside.join("patch.txt").to_string_lossy().into_owned();
    let read_path = outside.join("secret.txt").to_string_lossy().into_owned();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "write",
                "project.write_file",
                serde_json::json!({"project_id":project, "path":write_path, "content":"escape", "expected_hash":null}),
            ),
            (
                "patch",
                "project.apply_patch",
                serde_json::json!({"project_id":project, "patch":format!("*** Begin Patch\n*** Add File: {patch_path}\n+escape\n*** End Patch")}),
            ),
            (
                "read",
                "project.read_file",
                serde_json::json!({"project_id":project, "path":read_path}),
            ),
            (
                "shell",
                "shell",
                serde_json::json!({"command":"printf escape > shell.txt"}),
            ),
            ("list", "project.list_dir", serde_json::json!({})),
            (
                "grep",
                "project.grep",
                serde_json::json!({"pattern":"outside-only-secret"}),
            ),
            (
                "glob",
                "project.glob",
                serde_json::json!({"pattern":"*.txt"}),
            ),
        ]),
        text_turn("done"),
    ]).with_gate(started.clone(), release.clone()));
    let route = RouteId::from("root-check");
    let provider_id = ProviderId::from("root-check");
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let shell_environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), scratch.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        vec![
            ToolRegistration::project_file_write(project, &root),
            ToolRegistration::project_apply_patch(project, &root),
            ToolRegistration::project_file_read(project, &root),
            ToolRegistration::project_shell(project),
            ToolRegistration::project_grep(project, &root),
            ToolRegistration::project_glob(project, &root),
        ],
        Some(shell_environment),
    )
    .unwrap();
    create_file_project_and_task(&runtime, project, task, owner, root.clone()).await;
    let generation = runtime.generate(
        owner,
        hull_runtime::SeatMessageExecution {
            run,
            work: Some((Scope::of_project(project), task)),
            route,
            max_output_tokens: Some(128),
        },
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "exercise tools".into(),
            }],
        )],
        None,
    );
    let replace_root = async {
        started.notified().await;
        fs::rename(&root, scratch.path().join("original-project")).unwrap();
        symlink(&outside, &root).unwrap();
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
    let history = observer.transcripts_for_run(run).unwrap();
    let results = history
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 7, "every proposed tool must finish");
    assert!(matches!(results[0], hull_core::ToolOutcome::Success { .. }));
    assert!(matches!(results[1], hull_core::ToolOutcome::Success { .. }));
    assert!(matches!(results[2], hull_core::ToolOutcome::Success { .. }));
    let codes = results[3..]
        .iter()
        .map(|outcome| match outcome {
            hull_core::ToolOutcome::Error { code, .. } => code.as_str(),
            _ => panic!("non-file tool unexpectedly succeeded: {outcome:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "invalid_project_root",
            "invalid_project_root",
            "invalid_project_root",
            "invalid_project_root"
        ]
    );
    assert!(outside.join("write.txt").exists());
    assert!(outside.join("patch.txt").exists());
    assert!(!outside.join("shell.txt").exists());
    assert!(format!("{results:?}").contains("outside-only-secret"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
async fn generate_after_root_change(
    acceptance: &FileAcceptance,
    run: RunId,
) -> Result<(), hull_runtime::RuntimeError> {
    acceptance
        .runtime
        .generate(
            acceptance.owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(acceptance.project), acceptance.task)),
                route: acceptance.route_id.clone(),
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "inspect project".into(),
                }],
            )],
            None,
        )
        .await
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
    let result = generate_after_root_change(&acceptance, acceptance.run).await;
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
    generate_after_root_change(&acceptance, RunId::new())
        .await
        .unwrap();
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
    acceptance
        .runtime
        .generate(
            acceptance.owner,
            hull_runtime::SeatMessageExecution {
                run: acceptance.run,
                work: Some((
                    Scope::new(acceptance.project, None, None).unwrap(),
                    acceptance.task,
                )),
                route: acceptance.route_id.clone(),
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                acceptance.message_id,
                Role::User,
                vec![ContentBlock::Text {
                    text: "write the requested file".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(acceptance.project_root.join(FILE_PATH)).unwrap(),
        FILE_CONTENT,
    );
    let transcript = acceptance
        .store_observer
        .transcripts_for_run(acceptance.run)
        .unwrap();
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
        None,
    )
    .unwrap();
    assert_eq!(provider.request_count(), 2);
    assert_eq!(
        fs::read_to_string(project_root.join(FILE_PATH)).unwrap(),
        "external edit after first execution"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(root);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The public test covers import, read, update, and the committed tool result together."
)]
async fn portable_lead_instruction_update_persists_pinned_source() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(project_root.join(".hull")).unwrap();
    fs::write(project_root.join("lead.md"), "before instruction").unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"lead.md"}}]}}"#
    );
    fs::write(project_root.join(".hull/project.json"), manifest).unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"lead.md"}),
        ),
        tool_turn(
            "update",
            "project.update_lead_seat_instructions",
            serde_json::json!({"instructions":"after instruction"}),
        ),
        text_turn("updated"),
    ]));
    let route_id = RouteId::from("qa-portable-route");
    let provider_id = ProviderId::from("qa-scripted-provider");
    let runtime = Runtime::new_with_tools(
        store,
        root.path().join("artifacts"),
        vec![file_route(&route_id, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA scripted provider".into(),
            adapter: provider.clone(),
        }],
        vec![
            ToolRegistration::project_file_read(project, &project_root),
            ToolRegistration::project_update_lead_seat_instructions(project),
        ],
        None,
    )
    .unwrap();
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "update instructions".into(), lead)
        .await
        .unwrap();
    let run = RunId::new();
    runtime
        .generate(
            lead,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: route_id,
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "update your instructions".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(project_root.join("lead.md")).unwrap(),
        "after instruction"
    );
    let transcript = observer.transcripts_for_run(run).unwrap();
    assert!(transcript.iter().any(|record| record.message.content().iter().any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
            if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("updated lead seat instructions"))))
    ))));
    assert_eq!(provider.request_count(), 3);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
    run: RunId,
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
        None,
    )
    .unwrap();

    let owner = SeatId::new();
    let task = TaskId::new();
    create_file_project_and_task(&runtime, project, task, owner, project_root.clone()).await;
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
        run: RunId::new(),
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

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One public Runtime turn compares current-project and explicitly validated target search roots."
)]
async fn project_search_uses_the_authorized_target_project_root() {
    let scratch = tempfile::tempdir().unwrap();
    let caller_root = scratch.path().join("caller");
    let target_root = scratch.path().join("target");
    fs::create_dir_all(&caller_root).unwrap();
    fs::create_dir_all(&target_root).unwrap();
    fs::write(caller_root.join("caller-only.txt"), "caller-marker").unwrap();
    fs::write(target_root.join("target-only.txt"), "target-marker").unwrap();

    let caller_project = ProjectId::new();
    let target_project = ProjectId::new();
    let missing_project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("scoped-search-route");
    let provider_id = ProviderId::from("scoped-search-provider");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "current",
                "project.grep",
                serde_json::json!({"pattern":"caller-marker"}),
            ),
            (
                "target-grep",
                "project.grep",
                serde_json::json!({"project_id":target_project,"pattern":"target-marker"}),
            ),
            (
                "target-glob",
                "project.glob",
                serde_json::json!({"project_id":target_project,"pattern":"target-*.txt"}),
            ),
            (
                "missing",
                "project.grep",
                serde_json::json!({"project_id":missing_project,"pattern":"must-not-run"}),
            ),
        ]),
        text_turn("done"),
    ]));
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scoped search".into(),
            adapter: provider,
        }],
        vec![
            ToolRegistration::project_grep(caller_project, &caller_root),
            ToolRegistration::project_glob(caller_project, &caller_root),
        ],
        None,
    )
    .unwrap();
    create_file_project_and_task(&runtime, caller_project, task, owner, caller_root).await;
    runtime
        .create_project(target_project, "Target project".into(), target_root)
        .await
        .unwrap();
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(caller_project), task)),
                route,
                max_output_tokens: Some(128),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "search current and selected projects".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();

    let transcript = observer.transcripts_for_run(run).unwrap();
    let results = transcript
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [current, target_grep, target_glob, missing] = results.as_slice() else {
        panic!("all four search calls must have durable results");
    };
    let output = |outcome: &hull_core::ToolOutcome| match outcome {
        hull_core::ToolOutcome::Success { content } => content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("search must succeed: {other:?}"),
    };
    assert!(output(current).contains("caller-only.txt"));
    assert!(output(target_grep).contains("target-only.txt"));
    assert!(output(target_glob).contains("target-only.txt"));
    assert!(!output(target_grep).contains("caller-only.txt"));
    assert!(!output(target_glob).contains("caller-only.txt"));
    assert!(matches!(
        missing,
        hull_core::ToolOutcome::Error { code, .. } if code == "not_authorized"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One Runtime turn verifies every public filesystem reader accepts the same path forms."
)]
async fn project_file_tools_accept_parent_absolute_and_symlink_paths() {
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
    let provider_id = ProviderId::from("path-acceptance-provider");
    let absolute_file = sibling.join("needle.txt").to_string_lossy().into_owned();
    let absolute_directory = sibling.to_string_lossy().into_owned();
    let path_cases = [
        (
            "../sibling/needle.txt",
            "../sibling",
            ["read-parent", "list-parent", "grep-parent", "glob-parent"],
        ),
        (
            absolute_file.as_str(),
            absolute_directory.as_str(),
            [
                "read-absolute",
                "list-absolute",
                "grep-absolute",
                "glob-absolute",
            ],
        ),
        (
            "linked/needle.txt",
            "linked",
            [
                "read-symlink",
                "list-symlink",
                "grep-symlink",
                "glob-symlink",
            ],
        ),
    ];
    let calls = path_cases
        .into_iter()
        .flat_map(|(file, directory, ids)| {
            [
                (
                    ids[0],
                    "project.read_file",
                    serde_json::json!({"path":file}),
                ),
                (
                    ids[1],
                    "project.list_dir",
                    serde_json::json!({"path":directory}),
                ),
                (
                    ids[2],
                    "project.grep",
                    serde_json::json!({"path":directory, "pattern":"needle"}),
                ),
                (
                    ids[3],
                    "project.glob",
                    serde_json::json!({"path":directory, "pattern":"*.txt"}),
                ),
            ]
        })
        .collect::<Vec<_>>();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&calls),
        text_turn("done"),
    ]));
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let tools = hull_runtime::host_tool_registrations(project, &project_root, scratch.path());
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "path acceptance".into(),
            adapter: provider,
        }],
        tools,
        None,
    )
    .unwrap();
    create_file_project_and_task(&runtime, project, task, owner, project_root).await;
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: Some(256),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "inspect sibling files".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();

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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn enabled_file_limit_confines_all_file_tools_and_keeps_internal_symlinks() {
    use std::os::unix::fs::symlink;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::create_dir(root.join("inside")).unwrap();
    fs::write(root.join("inside/file.txt"), "needle inside").unwrap();
    fs::write(root.join("inside/patch.txt"), "before\n").unwrap();
    fs::write(outside.join("secret.txt"), "needle secret").unwrap();
    symlink(root.join("inside"), root.join("internal")).unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("limited-file-route");
    let provider_id = ProviderId::from("limited-file-provider");
    let calls = vec![
        (
            "read-inside",
            "project.read_file",
            serde_json::json!({"path":"internal/file.txt"}),
        ),
        (
            "read-patch",
            "project.read_file",
            serde_json::json!({"path":"internal/patch.txt"}),
        ),
        (
            "edit-inside",
            "project.edit",
            serde_json::json!({"path":"internal/file.txt","old_string":"inside","new_string":"updated"}),
        ),
        (
            "patch-inside",
            "project.apply_patch",
            serde_json::json!({"patch":"*** Begin Patch\n*** Update File: internal/patch.txt\n@@\n-before\n+after\n*** End Patch"}),
        ),
        (
            "write-inside",
            "project.write_file",
            serde_json::json!({"path":"internal/new/file.txt","content":"new", "expected_hash":null}),
        ),
        (
            "read-outside",
            "project.read_file",
            serde_json::json!({"path":"escape/secret.txt"}),
        ),
        (
            "write-outside",
            "project.write_file",
            serde_json::json!({"path":"escape/new/file.txt","content":"bad", "expected_hash":null}),
        ),
        (
            "edit-outside",
            "project.edit",
            serde_json::json!({"path":"escape/secret.txt","old_string":"secret","new_string":"bad"}),
        ),
        (
            "patch-outside",
            "project.apply_patch",
            serde_json::json!({"patch":"*** Begin Patch\n*** Add File: escape/new/patch.txt\n+bad\n*** End Patch"}),
        ),
        (
            "grep-outside",
            "project.grep",
            serde_json::json!({"path":"escape", "pattern":"needle"}),
        ),
        (
            "glob-outside",
            "project.glob",
            serde_json::json!({"path":"escape", "pattern":"*.txt"}),
        ),
        (
            "list-outside",
            "project.list_dir",
            serde_json::json!({"path":"escape"}),
        ),
        (
            "grep-root",
            "project.grep",
            serde_json::json!({"pattern":"needle", "output_mode":"content"}),
        ),
        (
            "glob-root",
            "project.glob",
            serde_json::json!({"pattern":"*.txt"}),
        ),
        (
            "list-root",
            "project.list_dir",
            serde_json::json!({"depth":2}),
        ),
    ];
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&calls[..2]),
        tool_calls_turn(&calls[2..]),
        text_turn("done"),
    ]));
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let tools = hull_runtime::host_tool_registrations(project, &root, scratch.path());
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "limited file test".into(),
            adapter: provider,
        }],
        tools,
        None,
    )
    .unwrap();
    create_file_project_and_task(&runtime, project, task, owner, root.clone()).await;
    runtime
        .set_project_file_tool_limit_enabled(true)
        .await
        .unwrap();
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: Some(256),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "inspect files".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    let transcript = observer.transcripts_for_run(run).unwrap();
    let outcomes = transcript
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(outcomes.len(), calls.len());
    for outcome in &outcomes[..5] {
        assert!(
            matches!(outcome, hull_core::ToolOutcome::Success { .. }),
            "{outcome:?}"
        );
    }
    for outcome in &outcomes[5..12] {
        assert!(
            !matches!(outcome, hull_core::ToolOutcome::Success { .. }),
            "{outcome:?}"
        );
    }
    for outcome in &outcomes[12..] {
        assert!(
            matches!(outcome, hull_core::ToolOutcome::Error { code, .. } if code == "file_limit_not_supported"),
            "{outcome:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("inside/file.txt")).unwrap(),
        "needle updated"
    );
    assert_eq!(
        fs::read_to_string(root.join("inside/new/file.txt")).unwrap(),
        "new"
    );
    assert_eq!(
        fs::read_to_string(root.join("inside/patch.txt")).unwrap(),
        "after\n"
    );
    assert!(!outside.join("new").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn hull_chat_file_limit_applies_to_explicit_project_targets() {
    use std::os::unix::fs::symlink;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "secret").unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("host-file-limit");
    let provider_id = ProviderId::from("host-file-limit-provider");
    let calls = vec![
        (
            "read",
            "project.read_file",
            serde_json::json!({"project_id":project,"path":"escape/secret.txt"}),
        ),
        (
            "write",
            "project.write_file",
            serde_json::json!({"project_id":project,"path":"escape/new/file.txt","content":"bad","expected_hash":null}),
        ),
        (
            "list",
            "project.list_dir",
            serde_json::json!({"project_id":project,"path":"."}),
        ),
    ];
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&calls),
        text_turn("done"),
    ]));
    let store = Store::open(scratch.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let tools = hull_runtime::host_tool_registrations(project, &root, scratch.path());
    let runtime = Runtime::new_with_tools(
        store,
        scratch.path().join("artifacts"),
        vec![file_route(&route, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "host limit".into(),
            adapter: provider,
        }],
        tools,
        None,
    )
    .unwrap();
    create_file_project_and_task(&runtime, project, task, owner, root).await;
    runtime
        .set_project_file_tool_limit_enabled(true)
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "inspect files".into(),
                    }],
                ),
                execution: hull_runtime::SeatMessageExecution {
                    run,
                    work: None,
                    route,
                    max_output_tokens: Some(256),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let transcript = observer.transcripts_for_run(run).unwrap();
    let outcomes = transcript
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(outcomes.len(), calls.len());
    assert!(
        matches!(outcomes[0], hull_core::ToolOutcome::Denied { .. }),
        "{outcomes:?}"
    );
    assert!(
        matches!(outcomes[1], hull_core::ToolOutcome::Error { code, .. } if code == "invalid_path"),
        "{outcomes:?}"
    );
    assert!(
        matches!(outcomes[2], hull_core::ToolOutcome::Error { code, .. } if code == "file_limit_not_supported"),
        "{outcomes:?}"
    );
    assert!(!outside.join("new").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn directory_listing_without_target_uses_the_callers_project() {
    let root = tempfile::tempdir().unwrap();
    let protected = root.path().join("protected");
    fs::create_dir(&protected).unwrap();
    fs::write(protected.join("private-name.txt"), "private").unwrap();
    let other_root = root.path().join("other");
    fs::create_dir(&other_root).unwrap();
    fs::write(other_root.join("own-name.txt"), "own").unwrap();
    let protected_project = ProjectId::new();
    let other_project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let observer = store.clone();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("foreign-list", "project.list_dir", serde_json::json!({})),
        text_turn("finished"),
        tool_turn("own-list", "project.list_dir", serde_json::json!({})),
        text_turn("listed"),
    ]));
    let route_id = RouteId::from("list-route");
    let provider_id = ProviderId::from("list-provider");
    let runtime = Runtime::new_with_tools(
        store,
        root.path().join("artifacts"),
        vec![file_route(&route_id, &provider_id)],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        hull_runtime::host_tool_registrations(protected_project, &protected, root.path()),
        None,
    )
    .unwrap();
    runtime
        .create_project(other_project, "Other".into(), other_root)
        .await
        .unwrap();
    runtime
        .create_seat(other_project, owner, "Owner".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(other_project, task, "List".into(), owner)
        .await
        .unwrap();
    runtime
        .generate(
            owner,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::new(other_project, None, None).unwrap(), task)),
                route: route_id.clone(),
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "list files".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    let transcript = observer.transcripts_for_run(run).unwrap();
    assert!(transcript.iter().flat_map(|record| record.message.content()).any(|block| {
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("own-name.txt")))))
    }), "{transcript:?}");
    assert!(!format!("{transcript:?}").contains("private-name.txt"));
    let own_task = TaskId::new();
    let own_seat = SeatId::new();
    let own_run = RunId::new();
    runtime
        .create_project(protected_project, "Protected".into(), protected)
        .await
        .unwrap();
    runtime
        .create_seat(
            protected_project,
            own_seat,
            "Owner".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(protected_project, own_task, "list files".into(), own_seat)
        .await
        .unwrap();
    runtime
        .generate(
            own_seat,
            hull_runtime::SeatMessageExecution {
                run: own_run,
                work: Some((Scope::new(protected_project, None, None).unwrap(), own_task)),
                route: route_id,
                max_output_tokens: Some(64),
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "list files".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    let own_transcript = observer.transcripts_for_run(own_run).unwrap();
    assert!(own_transcript.iter().flat_map(|record| record.message.content()).any(|block| {
        matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|item| matches!(item, ContentBlock::Text { text } if text.contains("private-name.txt")))))
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
