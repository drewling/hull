use super::*;
use crate::{CommandId, HostProviderRouteSettings, ProviderRegistration, ShutdownMode};
use hull_core::{
    ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, Scope, SeatId,
    SeatModelRoute, SeatModelTarget, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use std::sync::Arc;

fn scripted_routes_runtime(data_dir: &Path, turns: Vec<crate::testing::Turn>) -> (Runtime, Store) {
    let store = Store::open(data_dir.join("hull.sqlite")).unwrap();
    let provider = Arc::new(crate::testing::ScriptedProvider::new(turns));
    let route_ids = [RouteId::from("route-a"), RouteId::from("route-b")];
    let provider_ids = [
        ProviderId::from("provider-a"),
        ProviderId::from("provider-b"),
    ];
    let routes = route_ids
        .iter()
        .zip(&provider_ids)
        .zip(["model-a", "model-b"])
        .map(|((route, provider), model)| {
            Route::new(
                route.clone(),
                provider.clone(),
                "https://example.invalid",
                model,
                None,
            )
        })
        .collect();
    let providers = provider_ids
        .iter()
        .map(|id| {
            let concrete_adapter: Arc<crate::testing::ScriptedProvider> = Arc::clone(&provider);
            let adapter: Arc<dyn hull_providers::Provider> = concrete_adapter;
            ProviderRegistration {
                id: id.clone(),
                name: "Scripted provider".into(),
                adapter,
            }
        })
        .collect();
    let runtime =
        Runtime::new(store.clone(), data_dir.join("artifacts"), routes, providers).unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_ids[0].clone()),
            configured_routes: route_ids.to_vec(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    (runtime, store)
}

async fn scripted_generate(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    prompt: &str,
) -> Result<RunId, RuntimeError> {
    let run = RunId::new();
    runtime
        .generate_with_seat_model_selection(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: prompt.into(),
                }],
            )],
            Some(32),
            None,
        )
        .await?;
    Ok(run)
}

async fn seed_pending_selection(root: &Path) -> (ProjectId, SeatId, TaskId) {
    let (runtime, store) = scripted_routes_runtime(root, vec![]);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Invalid provider settings".into(),
            root.to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(CommandId::new(), project, task, "Work".into(), seat)
        .await
        .unwrap();
    let active_run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: active_run,
            target: RunTarget::Project { project, task },
            seat,
            route_id: "route-a".into(),
            model: "model-a".into(),
        })
        .unwrap();
    let target = SeatModelTarget::Explicit(SeatModelRoute::new("route-b").unwrap());
    let pending = runtime
        .request_seat_model_change(project, seat, 0, target.clone())
        .await
        .unwrap();
    assert_eq!(pending.pending, Some(target));
    store
        .finish_run(active_run, RunState::Completed, seat, None)
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (project, seat, task)
}

async fn environment(root: &Path) -> crate::ShellEnvironment {
    crate::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

async fn open_invalid_runtime(root: &Path, project: ProjectId) -> OpenHostRuntime {
    fs::write(root.join("provider-routes.json"), b"{").unwrap();
    open_host_runtime(root, project, root, environment(root).await)
        .await
        .unwrap()
}

#[tokio::test]
async fn public_host_open_reports_coordinator_contention_with_original_source() {
    use std::error::Error;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let error =
        match open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
            .await
        {
            Ok(_) => panic!("the existing coordinator must block a second open"),
            Err(error) => error,
        };
    assert!(matches!(
        error,
        OpenHostRuntimeError::CoordinatorBusy { direct: true, .. }
    ));
    assert!(matches!(
        error
            .source()
            .and_then(|source| source.downcast_ref::<hull_store::StoreError>()),
        Some(hull_store::StoreError::CoordinatorAlreadyRunning)
    ));
    drop(store);
}

#[test]
fn startup_domain_errors_preserve_wrapped_causes_and_reset_backups() {
    use std::error::Error;
    let wrapped = hull_store::StoreError::caused(
        hull_store::StoreError::CoordinatorAlreadyRunning,
        std::io::Error::other("wrapped-busy"),
    );
    let error = OpenHostRuntimeError::from_store_open(hull_store::StoreError::DataReset {
        backup: "hull.sqlite.v91.bak".to_owned(),
        source: Box::new(wrapped),
    });
    let OpenHostRuntimeError::DataReset { backup, source } = error else {
        panic!("backup must be preserved")
    };
    assert_eq!(backup, "hull.sqlite.v91.bak");
    assert!(matches!(
        *source,
        OpenHostRuntimeError::CoordinatorBusy { direct: false, .. }
    ));
    let cause = source
        .source()
        .and_then(|error| error.downcast_ref::<hull_store::StoreError>())
        .unwrap();
    assert!(matches!(cause, hull_store::StoreError::Caused { .. }));
    let sqlite = OpenHostRuntimeError::data_open(hull_store::StoreError::caused(
        hull_store::StoreError::SqliteTooOld {
            found: "private-version-detail".into(),
        },
        std::io::Error::other("wrapped-sqlite"),
    ));
    assert!(matches!(sqlite, OpenHostRuntimeError::SqliteTooOld { .. }));
    assert!(!sqlite.to_string().contains("private-version-detail"));
    let context_error = OpenHostRuntimeError::data_open(hull_store::StoreError::DataReset {
        backup: "context-backup".into(),
        source: Box::new(hull_store::StoreError::CoordinatorAlreadyRunning),
    });
    assert!(matches!(
        context_error,
        OpenHostRuntimeError::DataUnavailable { .. }
    ));
}

#[tokio::test]
async fn malformed_routes_allow_start_without_rewriting_config_or_replacing_data() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("hull.sqlite");
    let route_path = directory.path().join("provider-routes.json");
    drop(Store::open(&database).unwrap());
    fs::write(&route_path, b"{").unwrap();

    let opened =
        open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
            .await
            .unwrap();
    assert!(opened.route_settings.provider_config_unavailable);
    assert!(opened.route_settings.configured_routes.is_empty());
    assert!(opened.route_settings.default_route.is_none());
    assert!(matches!(
        opened.route_settings.provider_recovery_status(),
        crate::ProviderRecoveryStatus::Unavailable {
            reason: crate::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert!(opened.data_reset.is_none());
    assert!(!directory.path().join("hull.sqlite.v77.bak").exists());
    assert_eq!(fs::read(&route_path).unwrap(), b"{");

    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(opened);
    drop(Store::open(database).unwrap());
}

#[tokio::test]
async fn invalid_provider_settings_preserve_pending_model_during_generation() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (project, seat, task) = seed_pending_selection(root).await;
    let opened = open_invalid_runtime(root, project).await;
    assert!(opened.route_settings.provider_config_unavailable);
    assert!(opened.route_settings.configured_routes.is_empty());
    assert_eq!(fs::read(root.join("provider-routes.json")).unwrap(), b"{");
    let error = scripted_generate(&opened.runtime, project, task, seat, "try pending")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        RuntimeError::ProviderConfigurationUnavailable
    ));
    assert_eq!(error.to_string(), crate::PROVIDER_CHECK_FAILED_MESSAGE);
    let selection = opened
        .runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap();
    assert_eq!(
        selection.selection.pending,
        Some(SeatModelTarget::Explicit(
            SeatModelRoute::new("route-b").unwrap()
        ))
    );
    assert!(matches!(
        selection.pending_route,
        Some(crate::SeatModelRouteStatus::Unavailable {
            reason: crate::SeatModelUnavailableReason::ProviderConfigurationUnavailable,
        })
    ));
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn invalid_provider_settings_preserve_pending_model_during_wake() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (project, seat, task) = seed_pending_selection(root).await;
    let opened = open_invalid_runtime(root, project).await;
    let wake = hull_store::WakeIntent {
        id: hull_core::WakeId::new(),
        target: hull_core::WakeTarget::Project {
            project,
            task,
            seat,
        },
        decision: None,
        state: hull_store::WakeState::Pending,
        attempts: 0,
        revision: 0,
        next_attempt_at: None,
        last_failure: None,
        stop_reason: None,
        continuation_context: None,
    };
    let outcome = opened
        .runtime
        .dispatch_wake(crate::WakeDispatchInput {
            project: Some(project),
            wake,
            route: Some(RouteId::from("route-a")),
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        crate::WakeDispatchOutcome::Unavailable {
            reason: crate::WakeUnavailableReason::ProviderSettingsUnavailable,
            ..
        }
    ));
    let selection = opened
        .runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap();
    assert_eq!(
        selection.selection.pending,
        Some(SeatModelTarget::Explicit(
            SeatModelRoute::new("route-b").unwrap()
        ))
    );
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn repaired_provider_routes_apply_the_pending_model() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (project, seat, task) = seed_pending_selection(root).await;
    let opened = open_invalid_runtime(root, project).await;
    assert!(opened.route_settings.provider_config_unavailable);
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(opened);
    fs::write(
        root.join("provider-routes.json"),
        br#"{"default_route":"route-a","routes":[{"id":"route-a","provider_id":"provider-a","provider":"openai","endpoint":"https://api.openai.com/v1","model":"model-a"},{"id":"route-b","provider_id":"provider-b","provider":"openai","endpoint":"https://api.openai.com/v1","model":"model-b"}]}"#,
    )
    .unwrap();
    let (runtime, _store) =
        scripted_routes_runtime(root, vec![crate::testing::text_turn("repaired")]);
    let run = scripted_generate(&runtime, project, task, seat, "apply")
        .await
        .unwrap();
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.route_id, "route-b");
    let applied = runtime.seat_model_selection(project, seat).await.unwrap();
    let expected = SeatModelTarget::Explicit(SeatModelRoute::new("route-b").unwrap());
    assert_eq!(applied.selection.current, expected);
    assert_eq!(applied.selection.pending, None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn duplicate_provider_ids_and_native_model_colons_allow_start_without_rewriting_config() {
    let directory = tempfile::tempdir().unwrap();
    let route_path = directory.path().join("provider-routes.json");
    let invalid_configs = [
        serde_json::json!({
            "default_route": "primary",
            "routes": [
                {
                    "id": "primary",
                    "provider_id": "shared-provider",
                    "provider": "openai",
                    "endpoint": "https://api.openai.com/v1",
                    "model": "model-a"
                },
                {
                    "id": "secondary",
                    "provider_id": "shared-provider",
                    "provider": "anthropic",
                    "endpoint": "https://api.anthropic.com",
                    "model": "model-b"
                }
            ]
        })
        .to_string(),
        serde_json::json!({
            "default_route": "primary",
            "routes": [{
                "id": "primary",
                "provider_id": "openai-primary",
                "provider": "openai",
                "endpoint": "https://api.openai.com/v1",
                "model": "model-a:latest"
            }]
        })
        .to_string(),
    ];

    for config in invalid_configs {
        fs::write(&route_path, config.as_bytes()).unwrap();
        let opened =
            open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
                .await
                .unwrap();
        assert!(opened.route_settings.provider_config_unavailable);
        assert!(opened.route_settings.configured_routes.is_empty());
        assert!(opened.route_settings.default_route.is_none());
        assert_eq!(fs::read(&route_path).unwrap(), config.as_bytes());
        opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(opened);
    }
}

#[tokio::test]
async fn startup_reports_the_preserved_pre_order_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite");
    drop(Store::open(&path).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("CREATE TABLE preserved_marker(value TEXT)", [])
        .unwrap();
    connection
        .execute("INSERT INTO preserved_marker VALUES('old work')", [])
        .unwrap();
    connection
        .pragma_update(None, "user_version", hull_store::CURRENT_SCHEMA_VERSION - 1)
        .unwrap();
    drop(connection);
    let opened =
        open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
            .await
            .unwrap();
    let backup = format!(
        "hull.sqlite.v{}.bak",
        hull_store::CURRENT_SCHEMA_VERSION - 1
    );
    assert_eq!(opened.data_reset.as_deref(), Some(backup.as_str()));
    let saved = rusqlite::Connection::open(directory.path().join(backup)).unwrap();
    let old_work: String = saved
        .query_row("SELECT value FROM preserved_marker", [], |row| row.get(0))
        .unwrap();
    assert_eq!(old_work, "old work");
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn startup_failure_reports_the_moved_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite");
    drop(Store::open(&path).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);
    let result = open_host_runtime(
        directory.path(),
        ProjectId::new(),
        &directory.path().join("missing"),
        environment(directory.path()).await,
    )
    .await;
    let Err(error) = result else {
        panic!("missing project root must fail")
    };
    assert!(
        matches!(error, OpenHostRuntimeError::DataReset { ref backup, .. } if backup == "hull.sqlite.v77.bak")
    );
    assert!(directory.path().join("hull.sqlite.v77.bak").exists());
}

#[tokio::test]
async fn runtime_construction_error_keeps_reset_notice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite");
    drop(Store::open(&path).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 77).unwrap();
    drop(connection);
    let store = Store::open(&path).unwrap();
    let backup = store.moved_aside_as().map(str::to_owned);
    let route = hull_providers::Route::new(
        hull_providers::RouteId::from("duplicate"),
        hull_providers::ProviderId::from("provider"),
        "https://example.com",
        "model",
        None,
    );
    let result = Runtime::new_with_mcp_servers_and_hooks(
        store,
        directory.path().join("artifacts"),
        vec![route.clone(), route],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
    )
    .await;
    let Err(error) = result else {
        panic!("duplicate routes must fail")
    };
    let error = reset_error(backup, OpenHostRuntimeError::Runtime(error));
    assert!(
        matches!(error, OpenHostRuntimeError::DataReset { ref backup, source } if backup == "hull.sqlite.v77.bak" && matches!(*source, OpenHostRuntimeError::Runtime(RuntimeError::UnknownRoute)))
    );
}

#[tokio::test]
async fn project_free_host_reopens_without_creating_a_project() {
    let directory = tempfile::tempdir().unwrap();
    let opened =
        open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
            .await
            .unwrap();
    assert_eq!(
        opened
            .runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .len(),
        0
    );
    assert!(!directory.path().join("project-id").exists());
    assert!(matches!(
        opened
            .runtime
            .inner
            .hook_config_paths
            .as_ref()
            .map(|paths| &paths.scope),
        Some(crate::hooks::HookScope::Host { .. })
    ));
    assert!(
        opened
            .runtime
            .seat_transcript_runs(None, opened.runtime.hull_seat_id())
            .await
            .unwrap()
            .is_empty()
    );
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(opened);

    let reopened =
        open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
            .await
            .unwrap();
    assert!(
        reopened
            .runtime
            .seat_transcript_runs(None, reopened.runtime.hull_seat_id())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened
            .runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .len(),
        0
    );
    reopened
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn broken_project_mcp_does_not_block_host_but_explicit_entry_fails() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join(".mcp.json"), "{").unwrap();
    let project = ProjectId::new();
    let opened = open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
        .await
        .unwrap();
    opened
        .runtime
        .create_project(
            CommandId::new(),
            project,
            "Broken project".into(),
            project_root.clone(),
        )
        .await
        .unwrap();
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(opened);

    let reopened = open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
        .await
        .unwrap();
    assert!(matches!(
        reopened
            .runtime
            .register_host_project_context(&data_dir, project)
            .await,
        Err(OpenHostRuntimeError::McpConfig(_))
    ));
    assert!(
        reopened
            .runtime
            .seat_transcript_runs(None, reopened.runtime.hull_seat_id())
            .await
            .unwrap()
            .is_empty()
    );
    reopened
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
    drop(reopened);
    assert!(matches!(
        open_host_runtime(
            &data_dir,
            project,
            &project_root,
            environment(directory.path()).await
        )
        .await,
        Err(OpenHostRuntimeError::McpConfig(_))
    ));
}
