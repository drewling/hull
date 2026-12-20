use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use crate::{McpServerFailure, McpSession, Runtime, RuntimeError, ToolRegistration};

/// Where OAuth tokens for HTTP servers live, next to `mcp.json`.
pub(crate) fn auth_directory(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("mcp-auth")
}

/// How long host MCP servers may go unused before their processes are stopped to save memory.
/// The next run or call starts them again.
const IDLE_SHUTDOWN: Duration = Duration::from_secs(5 * 60);

impl Runtime {
    /// Records that a run or call needs the host servers, postponing idle shutdown.
    pub(crate) fn touch_host_mcp(&self) {
        if let Ok(mut context) = self.inner.host_mcp.write() {
            context.last_used = tokio::time::Instant::now();
        }
    }

    /// Starts the one idle reaper after at least one local host session connected.
    pub(crate) fn start_idle_host_mcp_reaper(&self) {
        // Only configured host servers can be recreated from the host registry after reaping.
        if self.inner.data_dir.is_none() {
            return;
        }
        if let Ok(mut context) = self.inner.host_mcp.write()
            && !context.idle_sessions.is_empty()
            && !context.reaper_running
        {
            context.reaper_running = true;
            tokio::spawn(stop_idle_host_mcp(Arc::downgrade(&self.inner)));
        }
    }

    /// Connects the local servers left unstarted at open. Concurrent first callers queue on the
    /// mutation gate, so one of them connects and the rest find the servers live.
    pub(crate) async fn start_host_mcp(&self) -> Result<(), RuntimeError> {
        self.start_host_mcp_when(|context| {
            context.start_pending || context.sessions.iter().any(|session| session.is_lost())
        })
        .await
    }

    /// Starts only the first configured-server discovery. A lost session reconnects when its MCP
    /// tool is invoked, so an ordinary response never waits for that server.
    pub(crate) async fn start_pending_host_mcp(&self) -> Result<(), RuntimeError> {
        self.start_host_mcp_when(|context| context.start_pending)
            .await
    }

    async fn start_host_mcp_when(
        &self,
        pending: impl Fn(&crate::HostMcpContext) -> bool,
    ) -> Result<(), RuntimeError> {
        self.touch_host_mcp();
        if !self
            .inner
            .host_mcp
            .read()
            .is_ok_and(|context| pending(&context))
        {
            return Ok(());
        }
        let _permit = self
            .inner
            .host_mcp_mutation_gate
            .acquire()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        if !self
            .inner
            .host_mcp
            .read()
            .is_ok_and(|context| pending(&context))
        {
            return Ok(());
        }
        self.refresh_host_mcp().await
    }

    /// Caller holds the host MCP mutation permit and an admitted public-operation token.
    pub(crate) async fn refresh_host_mcp(&self) -> Result<(), RuntimeError> {
        let data_dir = self
            .inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.user_data_dir.clone())
            .ok_or(RuntimeError::InvalidToolRegistration)?;
        let auth_directory = auth_directory(&data_dir);
        let (registrations, mut failures) = self
            .blocking_call(move || {
                crate::project_mcp_config::host_mcp_servers(&data_dir)
                    .map_err(|_| RuntimeError::StoreWorkerFailed)
            })
            .await?;
        let idle_server_keys: HashSet<_> = registrations
            .iter()
            .filter(|registration| {
                matches!(&registration.transport, crate::McpTransportConfig::Stdio(_))
            })
            .map(|registration| registration.key.clone())
            .collect();
        let (old_tools, old_sessions) = {
            let context = self
                .inner
                .host_mcp
                .read()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            (context.tools.clone(), context.sessions.clone())
        };
        let mut tools = HashMap::new();
        let mut sessions = Vec::new();
        let mut to_connect = Vec::new();
        for registration in registrations {
            if let Some(session) = old_sessions
                .iter()
                .find(|session| session.key() == &registration.key && !session.is_lost())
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
        let retired_servers: HashSet<_> = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .retired
            .iter()
            .map(|session| session.key().server().to_owned())
            .collect();
        to_connect.retain(|registration| {
            if retired_servers.contains(registration.key.server()) {
                failures.push(McpServerFailure {
                    server: registration.key.server().to_owned(),
                    reason: "MCP server shutdown failed.".into(),
                });
                false
            } else {
                true
            }
        });
        let environment = self.inner.shell_environment.current();
        let (connected, failed) = crate::tools::connect_mcp_servers(
            to_connect,
            environment.as_ref(),
            Some(&auth_directory),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        failures.extend(failed.into_iter().map(|(_, failure)| failure));
        for entry in connected {
            let session = entry.session.clone();
            match register_host_mcp_catalog(&mut tools, entry) {
                Ok(()) => sessions.push(session),
                Err(failure) => {
                    crate::tools::close_logged(std::slice::from_ref(&session)).await;
                    failures.push(failure);
                }
            }
        }
        {
            let mut context = self
                .inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            context.tools = tools;
            context.sessions = sessions;
            context.idle_sessions = context
                .sessions
                .iter()
                .filter(|session| idle_server_keys.contains(session.key()))
                .cloned()
                .collect();
            // Keep a retry pending if a login-shell capture completed while this deferred
            // refresh was trying without an environment. This lock deliberately precedes the
            // shell-state read, matching `Runtime::replace_shell_environment`.
            context.start_pending =
                environment.is_none() && self.inner.shell_environment.current().is_some();
        }
        drop(
            self.inner
                .changes
                .send(crate::RuntimeChange::Tools { project: None }),
        );
        self.start_idle_host_mcp_reaper();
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
            context
                .idle_sessions
                .retain(|session| !removed.iter().any(|old| Arc::ptr_eq(old, session)));
        }
        let mut failed = Vec::new();
        for session in removed {
            if session.drain_and_close().await.is_err() {
                failed.push(session.clone());
            }
        }
        if !failed.is_empty() {
            self.inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .retired
                .extend(failed);
        }
        Ok(())
    }
}

/// Stops the host servers once nothing has used them for [`IDLE_SHUTDOWN`]; the next
/// `start_host_mcp` connects them again. Ends with its Runtime or after the stop.
async fn stop_idle_host_mcp(weak: std::sync::Weak<crate::RuntimeInner>) {
    let idle_since = |weak: &std::sync::Weak<crate::RuntimeInner>| {
        let inner = weak.upgrade()?;
        let last_used = inner.host_mcp.read().ok()?.last_used;
        Some(last_used + IDLE_SHUTDOWN)
    };
    while let Some(deadline) = idle_since(&weak) {
        tokio::time::sleep_until(deadline).await;
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let runtime = Runtime { inner };
        let Ok(_permit) = runtime.inner.host_mcp_mutation_gate.acquire().await else {
            return;
        };
        // A run or call may have touched the servers while this waited for the gate.
        if idle_since(&weak).is_some_and(|deadline| deadline > tokio::time::Instant::now()) {
            continue;
        }
        let sessions = runtime
            .inner
            .host_mcp
            .read()
            .map(|context| context.idle_sessions.clone())
            .unwrap_or_default();
        // Pending first, so a run starting meanwhile waits for the gate and then reconnects.
        if let Ok(mut context) = runtime.inner.host_mcp.write() {
            context.start_pending = true;
            context.reaper_running = false;
        }
        if let Err(error) = runtime.retire_host_mcp_sessions(&sessions).await {
            tracing::warn!(%error, "stopping idle MCP servers failed");
        }
        return;
    }
}

pub(crate) fn register_host_mcp_catalog(
    tools: &mut HashMap<String, ToolRegistration>,
    entry: crate::tools::ConnectedMcpServer,
) -> Result<(), McpServerFailure> {
    let server = entry.session.key().server().to_owned();
    if host_mcp_catalog_conflicts(
        tools,
        &server,
        entry
            .catalog
            .tools
            .iter()
            .map(|schema| schema.name.as_str()),
    ) {
        return Err(McpServerFailure {
            server,
            reason: "MCP server tool name conflicts with another server.".into(),
        });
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
    Ok(())
}

fn host_mcp_catalog_conflicts<'a>(
    tools: &HashMap<String, ToolRegistration>,
    server: &str,
    mut tool_names: impl Iterator<Item = &'a str>,
) -> bool {
    tool_names.any(|tool| tools.contains_key(&crate::tools::mcp_tool_name(server, tool)))
}

#[cfg(test)]
mod tests {
    use hull_core::{ContentHash, ToolSchema};
    use std::collections::HashMap;

    #[test]
    fn rejects_a_catalog_when_separator_boundaries_make_its_tool_name_ambiguous() {
        let mut tools = HashMap::new();
        let existing = crate::tools::mcp_tool_name("a", "_b");
        tools.insert(
            existing.clone(),
            crate::ToolRegistration::lead(ToolSchema {
                name: existing,
                version: 1,
                schema: serde_json::json!({"type":"object"}),
                schema_hash: ContentHash::sha256(b"fixture"),
            }),
        );
        assert!(super::host_mcp_catalog_conflicts(
            &tools,
            "a_",
            ["b"].into_iter(),
        ));
    }
}
