//! Store/provider startup, separate from opt-in project tools and MCP.

use super::{
    HostProviderRoutes, OpenHostRuntime, OpenHostRuntimeError, load_host_provider_routes,
    load_project_mcp_servers,
};
use crate::{Runtime, RuntimeError};
use hull_core::ProjectId;
use hull_store::Store;
use std::{fs, path::Path};

/// Opens the host Store and configured provider routes without selecting a project.
///
/// No project identity, project tools, MCP servers, or project hooks are installed. The caller must create
/// the data directory first. Explicit project entry uses [`Runtime::register_host_project_context`].
///
/// Invalid or unreadable provider route files leave the Runtime without providers and remain
/// available for repair in Settings. Store or Runtime initialization failures are returned.
///
/// # Errors
/// Returns an error if the Store cannot be opened or Runtime initialization fails.
pub async fn open_project_free_host_runtime(
    data_dir: &Path,
    shell_environment: crate::ShellEnvironment,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    let host_cwd = tokio::fs::canonicalize(data_dir).await.map_err(|_| {
        OpenHostRuntimeError::Runtime(RuntimeError::LoginShellEnvironment(
            "data directory unavailable",
        ))
    })?;
    if !tokio::fs::metadata(&host_cwd)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
    {
        return Err(OpenHostRuntimeError::Runtime(
            RuntimeError::LoginShellEnvironment("data directory unavailable"),
        ));
    }
    let store_path = data_dir.join("hull.sqlite");
    let config_data_dir = data_dir.to_path_buf();
    // Started blocking work cannot be aborted. Cancellation can leave startup finishing in the
    // background until the blocking task returns, under the Store's existing coordinator lock.
    let (store, host_routes, provider_config_unavailable) =
        tokio::task::spawn_blocking(move || {
            let (routes, config_unavailable) = load_routes_for_startup(&config_data_dir);
            let store = Store::open(store_path).map_err(OpenHostRuntimeError::from)?;
            Ok::<_, OpenHostRuntimeError>((store, routes, config_unavailable))
        })
        .await
        .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
    let mut route_settings = host_routes.settings();
    route_settings.provider_config_unavailable = provider_config_unavailable;
    let data_reset = store.moved_aside_as().map(str::to_owned);
    let result = async {
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            store,
            data_dir.join("artifacts"),
            host_routes.routes,
            host_routes.providers,
            vec![crate::ToolRegistration::skill_with_roots(
                None,
                shell_environment.user_root.clone(),
            )],
            Vec::new(),
            Some(crate::hooks::HookConfigPaths {
                user_data_dir: host_cwd.clone(),
                user_root: shell_environment.user_root.clone(),
                scope: crate::hooks::HookScope::Host { cwd: host_cwd },
            }),
            Some(shell_environment),
        )
        .await
        .map_err(OpenHostRuntimeError::Runtime)?;
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .map_err(OpenHostRuntimeError::Runtime)?;
        Ok(OpenHostRuntime {
            runtime,
            route_settings,
            data_reset: data_reset.clone(),
        })
    }
    .await;
    result.map_err(|source| reset_error(data_reset, source))
}

/// Opens the shared host Store and registers project-bound tools, hooks and MCP alongside providers.
///
/// The caller owns project identity and project creation. The data directory must already exist.
/// Missing, malformed or unreadable route configuration starts without providers and remains
/// available for repair in Settings. Existing project-scoped CLI startup retains its fallback-root
/// behavior. Store, project configuration or root, and Runtime failures are returned.
///
/// # Errors
/// Returns an error if the Store cannot be opened, project configuration or root is invalid, or
/// Runtime initialization fails.
pub async fn open_host_runtime(
    data_dir: &Path,
    project: ProjectId,
    fallback_project_root: &Path,
    shell_environment: crate::ShellEnvironment,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    let store_path = data_dir.join("hull.sqlite");
    let fallback_project_root = fallback_project_root.to_path_buf();
    // A started blocking task cannot be aborted when this future is dropped. Since Runtime has
    // not been constructed yet, there is no Runtime worker drain tracking this Store open. A
    // cancelled startup may therefore finish opening/querying in the background. A retry may wait
    // on the Store's exclusive coordinator lock and, if opening has progressed far enough, SQLite.
    let (store, project_root) = tokio::task::spawn_blocking(move || {
        let store = Store::open(store_path).map_err(OpenHostRuntimeError::from)?;
        let project_root = match store.project_roster(project, 1) {
            Ok(roster) => Ok(roster.project.root),
            Err(hull_store::StoreError::ProjectNotFound) => Ok(fallback_project_root),
            Err(error) => Err(OpenHostRuntimeError::Store(error)),
        };
        Ok::<_, OpenHostRuntimeError>((store, project_root))
    })
    .await
    .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
    let data_reset = store.moved_aside_as().map(str::to_owned);
    let result = async {
        let project_root = project_root?;
        let runtime_data_dir = data_dir.to_path_buf();
        let config_data_dir = runtime_data_dir.clone();
        // This startup read is not cancellable once the blocking task starts. It has no side effects,
        // and the Store coordinator lock remains governed by the existing Store::open lifecycle.
        let (project_root, host_routes, provider_config_unavailable) =
            tokio::task::spawn_blocking(move || {
                let project_root =
                    fs::canonicalize(project_root).map_err(OpenHostRuntimeError::ProjectRoot)?;
                if !project_root.is_dir() {
                    return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                        "not a directory",
                    )));
                }
                let (host_routes, config_unavailable) = load_routes_for_startup(&config_data_dir);
                Ok::<_, OpenHostRuntimeError>((project_root, host_routes, config_unavailable))
            })
            .await
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
        let mut route_settings = host_routes.settings();
        route_settings.provider_config_unavailable = provider_config_unavailable;
        let tools = crate::tools::host_tool_registrations_with_user_root(
            project,
            &project_root,
            &runtime_data_dir,
            shell_environment.user_root.clone(),
        );
        let mcp_project_root = project_root.clone();
        let (servers, config_failures) = tokio::task::spawn_blocking(move || {
            load_project_mcp_servers(project, &mcp_project_root)
        })
        .await
        .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
        .map_err(OpenHostRuntimeError::McpConfig)?;
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            store,
            runtime_data_dir.join("artifacts"),
            host_routes.routes,
            host_routes.providers,
            tools,
            servers,
            Some(crate::hooks::HookConfigPaths {
                user_data_dir: runtime_data_dir,
                user_root: shell_environment.user_root.clone(),
                scope: crate::hooks::HookScope::Project { root: project_root },
            }),
            Some(shell_environment),
        )
        .await
        .map_err(OpenHostRuntimeError::Runtime)?;
        runtime
            .inner
            .mcp_failures
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .entry(project)
            .or_default()
            .extend(config_failures);
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .map_err(OpenHostRuntimeError::Runtime)?;
        runtime
            .set_host_project(project)
            .map_err(OpenHostRuntimeError::Runtime)?;
        Ok(OpenHostRuntime {
            runtime,
            route_settings,
            data_reset: data_reset.clone(),
        })
    }
    .await;
    result.map_err(|source| reset_error(data_reset, source))
}

fn load_routes_for_startup(data_dir: &Path) -> (HostProviderRoutes, bool) {
    match load_host_provider_routes(data_dir) {
        Ok(routes) => (routes, false),
        Err(error) => {
            tracing::warn!(%error, "provider settings are unavailable; starting without providers");
            (HostProviderRoutes::empty(), true)
        }
    }
}

fn reset_error(backup: Option<String>, source: OpenHostRuntimeError) -> OpenHostRuntimeError {
    match backup {
        Some(backup) => OpenHostRuntimeError::DataReset {
            backup,
            source: Box::new(source),
        },
        None => source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandId, HostProviderRouteSettings, ProviderRegistration, ShutdownMode};
    use hull_core::{
        ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, Scope, SeatId,
        SeatModelRoute, SeatModelSelectionOutcome, SeatModelTarget, TaskId,
    };
    use hull_providers::{ProviderId, Route, RouteId};
    use std::sync::Arc;

    fn scripted_routes_runtime(
        data_dir: &Path,
        turns: Vec<crate::testing::Turn>,
    ) -> (Runtime, Store) {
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
            .request_seat_model_change(CommandId::new(), project, seat, 0, target.clone())
            .await
            .unwrap();
        assert_eq!(pending.pending, Some(target));
        assert_eq!(pending.outcome, Some(SeatModelSelectionOutcome::Pending));
        store
            .finish_run(
                CommandId::new(),
                active_run,
                RunState::Completed,
                seat,
                None,
            )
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
        assert_eq!(
            selection.selection.outcome,
            Some(SeatModelSelectionOutcome::Pending)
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
            project,
            task,
            target: seat,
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
                project,
                wake,
                generate_command_id: CommandId::new(),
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
            selection.selection.outcome,
            Some(SeatModelSelectionOutcome::Pending)
        );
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
        assert_eq!(
            applied.selection.outcome,
            Some(SeatModelSelectionOutcome::Applied)
        );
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
            let opened = open_project_free_host_runtime(
                directory.path(),
                environment(directory.path()).await,
            )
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
                .seat_transcript_runs(None, hull_core::SeatId::HULL_LEAD)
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
                .seat_transcript_runs(None, hull_core::SeatId::HULL_LEAD)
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

        let reopened =
            open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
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
                .seat_transcript_runs(None, hull_core::SeatId::HULL_LEAD)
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
}
