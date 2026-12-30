//! Store/provider startup, separate from opt-in project tools and MCP.

use super::{HostProviderRoutes, OpenHostRuntime, OpenHostRuntimeError, load_host_provider_routes};
use crate::{Runtime, RuntimeError, ShellEnvironmentState, ToolRegistration};
use hull_core::ProjectId;
use hull_store::Store;
use std::path::Path;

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
    shell_environment: impl Into<ShellEnvironmentState>,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    open_project_free_host_runtime_inner(data_dir, shell_environment.into(), |_| Ok(())).await
}

/// Opens a Windows update candidate with the Store coordinator held through activation.
///
/// # Errors
/// Returns an error if the Store cannot be opened or the update helper rejects startup.
#[cfg(windows)]
pub async fn open_gated_update_host_runtime(
    data_dir: &Path,
    shell_environment: ShellEnvironmentState,
    nonce: String,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    open_project_free_host_runtime_inner(data_dir, shell_environment, move |store| {
        if store.moved_aside_as().is_some() {
            return Err(std::io::Error::other(
                "update would replace an unreadable Store",
            ));
        }
        crate::update::windows_transaction::health::wait_for_activation(&nonce)
    })
    .await
}

async fn open_project_free_host_runtime_inner(
    data_dir: &Path,
    shell_environment: ShellEnvironmentState,
    after_store_open: impl FnOnce(&Store) -> std::io::Result<()> + Send + 'static,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    let initial_environment = shell_environment.current();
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
    let mcp_environment = initial_environment.clone();
    // Started blocking work cannot be aborted. Cancellation can leave startup finishing in the
    // background until the blocking task returns, under the Store's existing coordinator lock.
    let (store, host_routes, provider_config_unavailable, mcp) =
        tokio::task::spawn_blocking(move || {
            // Opening the Store first lets its migration read the routes file as it was saved.
            eprintln!("hull: opening host store");
            let store = Store::open(store_path).map_err(OpenHostRuntimeError::from_store_open)?;
            after_store_open(&store).map_err(|source| OpenHostRuntimeError::DataUnavailable {
                source: Box::new(source),
            })?;
            eprintln!("hull: reading host routes");
            let (routes, config_unavailable) = load_routes_for_startup(&config_data_dir);
            eprintln!("hull: reading host MCP registry");
            let mcp = crate::project_mcp_config::host_mcp_servers(
                &config_data_dir,
                mcp_environment.as_ref(),
            )
            .map_err(|error| {
                OpenHostRuntimeError::McpConfig(
                    crate::project_mcp_config::HostMcpConfigError::Read(error),
                )
            })?;
            Ok::<_, OpenHostRuntimeError>((store, routes, config_unavailable, mcp))
        })
        .await
        .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
    let mut route_settings = host_routes.settings();
    let catalog_identities = host_routes.catalog_identities.clone();
    let seat_preference = host_routes.seat_preference;
    let auto_compact_percent = host_routes.auto_compact_percent;
    route_settings.provider_config_unavailable = provider_config_unavailable;
    let data_reset = store.moved_aside_as().map(str::to_owned);
    eprintln!("hull: initializing host runtime from store");
    async {
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            store,
            data_dir.join("artifacts"),
            Some(data_dir.to_path_buf()),
            host_routes.routes,
            host_routes.providers,
            vec![
                ToolRegistration::skill_with_scope(
                    None,
                    initial_environment
                        .as_ref()
                        .and_then(|environment| environment.user_root.clone()),
                ),
                crate::web_search::registration(data_dir),
                crate::web_fetch::registration(),
            ],
            mcp.0,
            Some(crate::hooks::HookConfigPaths {
                user_data_dir: host_cwd.clone(),
                user_root: None,
                scope: crate::hooks::HookScope::Host { cwd: host_cwd },
            }),
            shell_environment,
        )
        .await
        .map_err(OpenHostRuntimeError::Runtime)?;
        runtime
            .inner
            .mcp_failures
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .entry(None)
            .or_default()
            .extend(mcp.1);
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .catalog_identities = catalog_identities.into_iter().collect();
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .seat_preference = seat_preference;
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .auto_compact_percent = auto_compact_percent;
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .map_err(OpenHostRuntimeError::Runtime)?;
        runtime.follow_network(crate::network_path::system_network_path());
        Ok(OpenHostRuntime {
            runtime,
            route_settings,
            data_reset: data_reset.clone(),
        })
    }
    .await
    .map_err(|source| reset_error(data_reset, source))
}

/// Opens the shared host Store and registers project-bound tools, hooks and MCP alongside providers.
///
/// The project must already be saved and the data directory must exist. Missing, malformed or
/// unreadable route configuration starts without providers and remains available for repair in
/// Settings. Store, project configuration or root, and Runtime failures are returned.
///
/// # Errors
/// Returns an error if the Store cannot be opened, project configuration or root is invalid, or
/// Runtime initialization fails.
pub async fn open_host_runtime(
    data_dir: &Path,
    project: ProjectId,
    shell_environment: crate::ShellEnvironment,
) -> Result<OpenHostRuntime, OpenHostRuntimeError> {
    let store_path = data_dir.join("hull.sqlite");
    // A started blocking task cannot be aborted when this future is dropped. Since Runtime has
    // not been constructed yet, there is no Runtime worker drain tracking this Store open. A
    // cancelled startup may therefore finish opening/querying in the background. A retry may wait
    // on the Store's exclusive coordinator lock and, if opening has progressed far enough, SQLite.
    let (store, project_root) = tokio::task::spawn_blocking(move || {
        let store = Store::open(store_path).map_err(OpenHostRuntimeError::from_store_open)?;
        let project_root = store
            .project_root(project)
            .map_err(OpenHostRuntimeError::data_open);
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
                hull_store::validate_project_root(&project_root).map_err(|error| {
                    OpenHostRuntimeError::ProjectRoot(std::io::Error::other(error))
                })?;
                let (host_routes, config_unavailable) = load_routes_for_startup(&config_data_dir);
                Ok::<_, OpenHostRuntimeError>((project_root, host_routes, config_unavailable))
            })
            .await
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
        let mut route_settings = host_routes.settings();
        let catalog_identities = host_routes.catalog_identities.clone();
        let seat_preference = host_routes.seat_preference;
        let auto_compact_percent = host_routes.auto_compact_percent;
        route_settings.provider_config_unavailable = provider_config_unavailable;
        let tools = crate::tools::host_tool_registrations_with_user_root(
            project,
            &runtime_data_dir,
            shell_environment.user_root.clone(),
            [None, None],
        );
        let mcp_data_dir = runtime_data_dir.clone();
        let mcp_environment = shell_environment.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            crate::project_mcp_config::host_mcp_servers(&mcp_data_dir, Some(&mcp_environment))
                .map_err(|error| {
                    OpenHostRuntimeError::McpConfig(
                        crate::project_mcp_config::HostMcpConfigError::Read(error),
                    )
                })
        })
        .await
        .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))??;
        let runtime = Runtime::new_with_mcp_servers_and_hooks(
            store,
            runtime_data_dir.join("artifacts"),
            Some(runtime_data_dir.clone()),
            host_routes.routes,
            host_routes.providers,
            tools,
            loaded.0,
            Some(crate::hooks::HookConfigPaths {
                user_data_dir: runtime_data_dir,
                user_root: None,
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
            .entry(None)
            .or_default()
            .extend(loaded.1);
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .catalog_identities = catalog_identities.into_iter().collect();
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .seat_preference = seat_preference;
        runtime
            .inner
            .route_registry
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .auto_compact_percent = auto_compact_percent;
        runtime
            .set_initial_host_provider_route_settings(route_settings.clone())
            .map_err(OpenHostRuntimeError::Runtime)?;
        runtime.follow_network(crate::network_path::system_network_path());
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
mod tests;
