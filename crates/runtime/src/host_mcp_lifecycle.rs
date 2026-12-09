use std::{collections::HashMap, sync::Arc};

use crate::{McpServerFailure, McpSession, Runtime, RuntimeError, ToolRegistration};

/// Where OAuth tokens for HTTP servers live, next to `mcp.json`.
pub(crate) fn auth_directory(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("mcp-auth")
}

impl Runtime {
    pub(super) fn ensure_host_mcp_refresh_available(&self) -> Result<(), RuntimeError> {
        let context = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if context.retired.is_empty() && !context.refresh_failed {
            Ok(())
        } else {
            Err(RuntimeError::McpRefreshUnavailable)
        }
    }

    /// Caller holds the host MCP mutation permit and an admitted public-operation token.
    pub(crate) async fn refresh_host_mcp(&self) -> Result<(), RuntimeError> {
        let result = self.refresh_host_mcp_inner().await;
        if result.is_err()
            && let Ok(mut context) = self.inner.host_mcp.write()
        {
            context.refresh_failed = true;
        }
        result
    }

    async fn refresh_host_mcp_inner(&self) -> Result<(), RuntimeError> {
        let data_dir = self
            .inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.user_data_dir.clone())
            .ok_or(RuntimeError::InvalidToolRegistration)?;
        let auth_directory = auth_directory(&data_dir);
        #[cfg(windows)]
        let data_root = crate::host_mcp_registry::clone_pinned_data_root(self)
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        let (registrations, mut failures) = self
            .blocking_call(move || {
                #[cfg(windows)]
                let loaded =
                    crate::project_mcp_config::host_mcp_servers_pinned(&data_root, &data_dir);
                #[cfg(not(windows))]
                let loaded = crate::project_mcp_config::host_mcp_servers(&data_dir);
                loaded.map_err(|_| RuntimeError::StoreWorkerFailed)
            })
            .await?;
        let (old_tools, old_sessions) = {
            let context = self
                .inner
                .host_mcp
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if !context.retired.is_empty() {
                return Err(RuntimeError::McpShutdown);
            }
            (context.tools.clone(), context.sessions.clone())
        };
        let mut tools = HashMap::new();
        let mut sessions = Vec::new();
        let mut to_connect = Vec::new();
        for registration in registrations {
            if let Some(session) = old_sessions
                .iter()
                .find(|session| session.key() == &registration.key)
            {
                tools.extend(old_tools.iter().filter(|(_, tool)| {
                    matches!(&tool.backend, crate::ToolBackend::Mcp { session: owner, .. } if Arc::ptr_eq(owner, session))
                }).map(|(name, tool)| (name.clone(), tool.clone())));
                sessions.push(session.clone());
            } else {
                to_connect.push(registration);
            }
        }
        let removed: Vec<_> = old_sessions
            .into_iter()
            .filter(|old| !sessions.iter().any(|current| Arc::ptr_eq(old, current)))
            .collect();
        self.retire_host_mcp_sessions(&removed).await?;
        let (connected, failed) = crate::tools::connect_mcp_servers(
            to_connect,
            self.inner.shell_environment.as_ref(),
            Some(&auth_directory),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        failures.extend(failed.into_iter().map(|(_, failure)| failure));
        self.add_host_mcp_connections(connected, &mut tools, &mut sessions, &mut failures)
            .await;
        {
            let mut context = self
                .inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            context.tools = tools;
            context.sessions = sessions;
        }
        self.inner
            .mcp_failures
            .write()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .insert(None, failures);
        Ok(())
    }

    async fn retire_host_mcp_sessions(
        &self,
        removed: &[Arc<McpSession>],
    ) -> Result<(), RuntimeError> {
        {
            let mut context = self
                .inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            for session in removed {
                session
                    .retire()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            }
            context.tools.retain(|_, tool| {
                !matches!(&tool.backend, crate::ToolBackend::Mcp { session, .. } if removed.iter().any(|old| Arc::ptr_eq(old, session)))
            });
            context
                .sessions
                .retain(|session| !removed.iter().any(|old| Arc::ptr_eq(old, session)));
        }
        let mut failed = Vec::new();
        for session in removed {
            if session.drain_and_close().await.is_err() {
                failed.push(session.clone());
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            self.inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .retired
                .extend(failed);
            Err(RuntimeError::StoreWorkerFailed)
        }
    }

    async fn add_host_mcp_connections(
        &self,
        connected: Vec<crate::tools::ConnectedMcpServer>,
        tools: &mut HashMap<String, ToolRegistration>,
        sessions: &mut Vec<Arc<McpSession>>,
        failures: &mut Vec<McpServerFailure>,
    ) {
        let mut host_schemas = crate::tools::host::tool_schemas();
        host_schemas.extend(
            crate::tools::project_scoped_tool_registrations(hull_core::ProjectId::new())
                .into_iter()
                .map(|tool| tool.schema().clone()),
        );
        for entry in connected {
            let collision = entry.catalog.tools.iter().any(|schema| {
                host_schemas.iter().any(|host| host.name == schema.name)
                    || matches!(
                        schema.name.as_str(),
                        "github_skill_install" | "project.ask_user" | "todo"
                    )
                    || tools.contains_key(&schema.name)
                    || self
                        .inner
                        .tools
                        .keys()
                        .any(|(_, name)| name == &schema.name)
                    || self
                        .inner
                        .project_host_contexts
                        .read()
                        .is_ok_and(|contexts| {
                            contexts
                                .values()
                                .any(|context| context.tools.contains_key(&schema.name))
                        })
            });
            if collision {
                failures.push(McpServerFailure {
                    server: entry.session.key().server().to_owned(),
                    reason: "tool name conflicts with another tool".into(),
                });
                crate::tools::close_logged(std::slice::from_ref(&entry.session)).await;
                continue;
            }
            for schema in entry.catalog.tools {
                let registration = ToolRegistration::mcp(
                    None,
                    entry.session.clone(),
                    entry.catalog.revision.clone(),
                    schema,
                );
                tools.insert(registration.schema().name.clone(), registration);
            }
            sessions.push(entry.session);
        }
    }
}
