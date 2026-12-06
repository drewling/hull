use super::*;
use crate::{HostProviderRouteSettings, ProviderRegistration, ShutdownMode};
use hull_core::{
    ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, Scope, SeatId,
    SeatModelRoute, TaskId,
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

async fn seed_saved_selection(root: &Path) -> (ProjectId, SeatId, TaskId) {
    let (runtime, store) = scripted_routes_runtime(root, vec![]);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            project,
            "Invalid provider settings".into(),
            root.to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Work".into(), seat)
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
    let target = SeatModelRoute::new("route-b").unwrap();
    runtime
        .request_seat_model_change(project, seat, target)
        .await
        .unwrap();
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

#[test]
fn startup_domain_errors_preserve_wrapped_causes_and_reset_backups() {
    use std::error::Error;
    let wrapped = hull_store::StoreError::caused(
        hull_store::StoreError::Open(hull_store::StoreOpenError::CoordinatorAlreadyRunning),
        std::io::Error::other("wrapped-busy"),
    );
    let error = OpenHostRuntimeError::from_store_open(hull_store::StoreError::Open(
        hull_store::StoreOpenError::DataReset {
            backup: "hull.sqlite.v91.bak".to_owned(),
            source: Box::new(wrapped),
        },
    ));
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
        hull_store::StoreError::Open(hull_store::StoreOpenError::SqliteTooOld {
            found: "private-version-detail".into(),
        }),
        std::io::Error::other("wrapped-sqlite"),
    ));
    assert!(matches!(sqlite, OpenHostRuntimeError::SqliteTooOld { .. }));
    assert!(!sqlite.to_string().contains("private-version-detail"));
    let context_error = OpenHostRuntimeError::data_open(hull_store::StoreError::Open(
        hull_store::StoreOpenError::DataReset {
            backup: "context-backup".into(),
            source: Box::new(hull_store::StoreError::Open(
                hull_store::StoreOpenError::CoordinatorAlreadyRunning,
            )),
        },
    ));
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
async fn invalid_provider_settings_preserve_saved_model_during_generation() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (project, seat, task) = seed_saved_selection(root).await;
    let opened = open_invalid_runtime(root, project).await;
    assert!(opened.route_settings.provider_config_unavailable);
    assert!(opened.route_settings.configured_routes.is_empty());
    assert_eq!(fs::read(root.join("provider-routes.json")).unwrap(), b"{");
    let error = scripted_generate(&opened.runtime, project, task, seat, "try saved")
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
        selection.selection.current,
        Some(SeatModelRoute::new("route-b").unwrap())
    );
    assert!(matches!(
        selection.current_route,
        crate::SeatModelRouteStatus::Unavailable {
            reason: crate::SeatModelUnavailableReason::ProviderConfigurationUnavailable,
        }
    ));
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
async fn broken_project_mcp_does_not_block_host_and_explicit_import_fails() {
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
        .create_project(project, "Broken project".into(), project_root.clone())
        .await
        .unwrap();
    opened.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(opened);

    let reopened = open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
        .await
        .unwrap();
    reopened
        .runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();
    assert!(
        reopened
            .runtime
            .preview_project_mcp_import(project)
            .await
            .is_err()
    );
    assert_eq!(fs::read(project_root.join(".mcp.json")).unwrap(), b"{");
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
    let project_host = open_host_runtime(
        &data_dir,
        project,
        &project_root,
        environment(directory.path()).await,
    )
    .await
    .unwrap();
    project_host
        .runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}
