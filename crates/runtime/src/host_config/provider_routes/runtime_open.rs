//! Store/provider startup, separate from opt-in project tools and MCP.

use super::{
    OpenHostRuntime, OpenHostRuntimeError, load_host_provider_routes, load_project_mcp_servers,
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
/// # Errors
/// Returns an error if the Store or host provider configuration cannot be opened, or Runtime
/// initialization fails.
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
        .map_err(|_| {
            OpenHostRuntimeError::Runtime(RuntimeError::LoginShellEnvironment(
                "data directory unavailable",
            ))
        })?
        .is_dir()
    {
        return Err(OpenHostRuntimeError::Runtime(
            RuntimeError::LoginShellEnvironment("data directory unavailable"),
        ));
    }
    let store_path = data_dir.join("hull.sqlite");
    let config_data_dir = data_dir.to_path_buf();
    // Started blocking work cannot be aborted. Cancellation can leave startup finishing in the
    // background until the blocking task returns, under the Store's existing coordinator lock.
    let (store, host_routes) = tokio::task::spawn_blocking(move || {
        let routes = load_host_provider_routes(&config_data_dir)
            .map_err(OpenHostRuntimeError::ProviderConfig)?;
        let store = Store::open(store_path).map_err(OpenHostRuntimeError::from)?;
        Ok::<_, OpenHostRuntimeError>((store, routes))
    })
    .await
    .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
    let route_settings = host_routes.settings();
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
/// Missing route configuration is valid and produces an empty route set; malformed configuration
/// fails closed. Existing project-scoped CLI startup retains its fallback-root behavior.
///
/// # Errors
/// Returns an error if the Store cannot be opened, configuration or project root is invalid, or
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
        let (project_root, host_routes) = tokio::task::spawn_blocking(move || {
            let project_root =
                fs::canonicalize(project_root).map_err(OpenHostRuntimeError::ProjectRoot)?;
            if !project_root.is_dir() {
                return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                    "not a directory",
                )));
            }
            let host_routes = load_host_provider_routes(&config_data_dir)
                .map_err(OpenHostRuntimeError::ProviderConfig)?;
            Ok::<_, OpenHostRuntimeError>((project_root, host_routes))
        })
        .await
        .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
        let route_settings = host_routes.settings();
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
    use crate::{CommandId, ShutdownMode};

    async fn environment(root: &Path) -> crate::ShellEnvironment {
        crate::capture_login_shell_environment(
            Path::new("/bin/sh"),
            vec![("HOME".into(), root.as_os_str().to_owned())],
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn invalid_routes_leave_the_previous_database_in_place() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite");
        drop(Store::open(&path).unwrap());
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", 77).unwrap();
        drop(connection);
        fs::write(directory.path().join("provider-routes.json"), "{").unwrap();

        assert!(matches!(
            open_project_free_host_runtime(directory.path(), environment(directory.path()).await)
                .await,
            Err(OpenHostRuntimeError::ProviderConfig(_))
        ));
        assert!(!directory.path().join("hull.sqlite.v77.bak").exists());
        let connection = rusqlite::Connection::open(path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 77);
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
