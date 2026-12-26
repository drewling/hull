use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use hull_mcp::SessionKey;
use tokio_util::sync::CancellationToken;

use crate::{
    HostMcpTestFailure, McpServerFailure, McpSession, Runtime, RuntimeError, ToolRegistration,
    tools::ConnectedMcpServer,
};

/// Where OAuth tokens for HTTP servers live, next to `mcp.json`.
pub(crate) fn auth_directory(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("mcp-auth")
}

/// How long host MCP servers may go unused before their processes are stopped to save memory.
/// The next run or call starts them again.
const IDLE_SHUTDOWN: Duration = Duration::from_secs(5 * 60);

/// How long a turn waits for a server it has not tried before. A slower one joins when it connects.
const FIRST_CONNECT_GRACE: Duration = Duration::from_secs(1);

/// One host server still connecting in the background.
pub(crate) struct ConnectingHostMcp {
    /// Abandons the attempt. Never cancel it after success: the session's token descends from it.
    abandon: CancellationToken,
    /// Cancelled once the attempt is published or discarded.
    done: CancellationToken,
    started: tokio::time::Instant,
}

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

    /// Reconnects stopped or lost servers for a call to `tool`, and waits only for the server
    /// that owns it.
    pub(crate) async fn start_host_mcp_for(&self, tool: &str) -> Result<(), RuntimeError> {
        self.start_host_mcp_when(|context| {
            context.start_pending || context.sessions.iter().any(|session| session.is_lost())
        })
        .await?;
        let owners: Vec<_> = self.inner.host_mcp.read().map_or_else(
            |_| Vec::new(),
            |context| {
                context
                    .connecting
                    .iter()
                    .filter(|(key, _)| {
                        tool.starts_with(&crate::tools::mcp_tool_name(key.server(), ""))
                    })
                    .map(|(_, attempt)| attempt.done.clone())
                    .collect()
            },
        );
        for done in owners {
            done.cancelled().await;
        }
        Ok(())
    }

    /// Starts the first configured-server discovery without letting a slow server hold the turn:
    /// waits for servers that connected before, briefly for untried ones and not at all for ones
    /// that failed. A lost session reconnects when its MCP tool is invoked.
    pub(crate) async fn start_pending_host_mcp(&self) -> Result<(), RuntimeError> {
        self.start_host_mcp_when(|context| context.start_pending)
            .await?;
        let waits: Vec<_> = self.inner.host_mcp.read().map_or_else(
            |_| Vec::new(),
            |context| {
                context
                    .connecting
                    .iter()
                    .filter_map(|(key, attempt)| {
                        let limit = match context.listed.get(key) {
                            Some(true) => None,
                            Some(false) => return None,
                            None => Some(attempt.started + FIRST_CONNECT_GRACE),
                        };
                        Some((attempt.done.clone(), limit))
                    })
                    .collect()
            },
        );
        futures_util::future::join_all(waits.into_iter().map(|(done, limit)| async move {
            match limit {
                Some(limit) => {
                    // Running out of grace is expected; the server joins the list later.
                    tokio::time::timeout_at(limit, done.cancelled()).await.ok();
                }
                None => done.cancelled().await,
            }
        }))
        .await;
        Ok(())
    }

    /// Waits for every server still connecting; the connect timeout bounds each one.
    pub(crate) async fn host_mcp_connected(&self) {
        let pending: Vec<_> = self.inner.host_mcp.read().map_or_else(
            |_| Vec::new(),
            |context| {
                context
                    .connecting
                    .values()
                    .map(|attempt| attempt.done.clone())
                    .collect()
            },
        );
        for done in pending {
            done.cancelled().await;
        }
    }

    /// The names of the servers still connecting.
    pub(crate) fn connecting_host_mcp(&self) -> HashSet<String> {
        self.inner.host_mcp.read().map_or_else(
            |_| HashSet::new(),
            |context| {
                context
                    .connecting
                    .keys()
                    .map(|key| key.server().to_owned())
                    .collect()
            },
        )
    }

    /// Abandons attempts for servers `keep` rejects, so their results are discarded.
    pub(crate) fn abandon_connecting_host_mcp(&self, keep: impl Fn(&SessionKey) -> bool) {
        if let Ok(mut context) = self.inner.host_mcp.write() {
            context.connecting.retain(|key, attempt| {
                let keep = keep(key);
                if !keep {
                    attempt.abandon.cancel();
                }
                keep
            });
        }
    }

    /// Abandons every attempt and waits for it to end, for shutdown.
    pub(crate) async fn stop_connecting_host_mcp(&self) {
        let attempts: Vec<_> = self.inner.host_mcp.write().map_or_else(
            |_| Vec::new(),
            |mut context| {
                context
                    .connecting
                    .drain()
                    .map(|(_, attempt)| attempt)
                    .collect()
            },
        );
        for attempt in attempts {
            attempt.abandon.cancel();
            attempt.done.cancelled().await;
        }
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
    /// Removes what the registry no longer names and starts connecting the rest in the
    /// background. Release the permit before waiting with `host_mcp_connected`.
    pub(crate) async fn refresh_host_mcp(&self) -> Result<(), RuntimeError> {
        let data_dir = self
            .inner
            .hook_config_paths
            .as_ref()
            .map(|paths| paths.user_data_dir.clone())
            .ok_or(RuntimeError::InvalidToolRegistration)?;
        let auth_directory = auth_directory(&data_dir);
        let environment = self.inner.shell_environment.current();
        let shell = environment.clone();
        let (registrations, mut failures) = self
            .blocking_call(move || {
                crate::project_mcp_config::host_mcp_servers(&data_dir, shell.as_ref())
                    .map_err(|_| RuntimeError::StoreWorkerFailed)
            })
            .await?;
        let wanted: HashSet<_> = registrations
            .iter()
            .map(|registration| registration.key.clone())
            .collect();
        self.abandon_connecting_host_mcp(|key| wanted.contains(key));
        let removed: Vec<_> = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .sessions
            .iter()
            .filter(|session| !wanted.contains(session.key()) || session.is_lost())
            .cloned()
            .collect();
        self.retire_host_mcp_sessions(&removed).await?;
        {
            let mut context = self
                .inner
                .host_mcp
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let retired_servers: HashSet<_> = context
                .retired
                .iter()
                .map(|session| session.key().server().to_owned())
                .collect();
            let mut to_connect = Vec::new();
            for registration in registrations {
                let key = &registration.key;
                if retired_servers.contains(key.server()) {
                    failures.push(McpServerFailure {
                        server: key.server().to_owned(),
                        reason: "It didn’t shut down cleanly. Restart Hull.".into(),
                    });
                } else if !context.connecting.contains_key(key)
                    && !context.sessions.iter().any(|session| session.key() == key)
                {
                    to_connect.push(registration);
                }
            }
            // Before the attempts start, so none of their failures is overwritten.
            self.inner
                .mcp_failures
                .write()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .insert(None, failures);
            for registration in to_connect {
                let key = registration.key.clone();
                let attempt = ConnectingHostMcp {
                    abandon: CancellationToken::new(),
                    done: CancellationToken::new(),
                    started: tokio::time::Instant::now(),
                };
                let abandon = attempt.abandon.clone();
                let done = attempt.done.clone().drop_guard();
                context.connecting.insert(key.clone(), attempt);
                let local = matches!(&registration.transport, crate::McpTransportConfig::Stdio(_));
                let weak = std::sync::Arc::downgrade(&self.inner);
                let environment = environment.clone();
                let auth_directory = auth_directory.clone();
                tokio::spawn(async move {
                    let _done = done;
                    let result = crate::tools::connect_with_timeout(
                        registration,
                        environment.as_ref(),
                        Some(&auth_directory),
                        abandon.clone(),
                    )
                    .await;
                    // A dropped Runtime drops the session, which stops its child.
                    if let Some(inner) = weak.upgrade() {
                        Runtime { inner }
                            .publish_host_mcp(key, local, &abandon, result)
                            .await;
                    }
                });
            }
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
        Ok(())
    }

    /// Adds a connected server's tools, or records why it failed, unless it was abandoned.
    async fn publish_host_mcp(
        &self,
        key: SessionKey,
        local: bool,
        abandon: &CancellationToken,
        result: Result<ConnectedMcpServer, HostMcpTestFailure>,
    ) {
        let unused = {
            let Ok(mut context) = self.inner.host_mcp.write() else {
                return;
            };
            // Read under the lock that abandons: the key may now hold this attempt's replacement.
            if abandon.is_cancelled() || context.connecting.remove(&key).is_none() {
                result.ok().map(|entry| entry.session)
            } else {
                let mut unused = None;
                let published = match result {
                    Ok(entry) => {
                        let session = entry.session.clone();
                        match register_host_mcp_catalog(&mut context.tools, entry) {
                            Ok(()) => {
                                if local {
                                    context.idle_sessions.push(session.clone());
                                }
                                context.sessions.push(session);
                                Ok(())
                            }
                            Err(failure) => {
                                unused = Some(session);
                                Err(failure)
                            }
                        }
                    }
                    Err(reason) => Err(McpServerFailure {
                        server: key.server().to_owned(),
                        reason: reason.reason().into(),
                    }),
                };
                context.listed.insert(key, published.is_ok());
                if let Err(failure) = published
                    && let Ok(mut failures) = self.inner.mcp_failures.write()
                {
                    failures.entry(None).or_default().push(failure);
                }
                unused
            }
        };
        if let Some(session) = unused {
            crate::tools::close_logged(std::slice::from_ref(&session)).await;
        }
        drop(
            self.inner
                .changes
                .send(crate::RuntimeChange::Tools { project: None }),
        );
        self.start_idle_host_mcp_reaper();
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
            reason: "One of its tools has the same name as another server’s tool.".into(),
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

    #[tokio::test]
    async fn an_abandoned_attempt_leaves_its_replacement_connecting() {
        let root = tempfile::tempdir().unwrap();
        let runtime = crate::tests::test_runtime_with_tools(
            root.path(),
            std::sync::Arc::new(crate::testing::ScriptedProvider::new(Vec::new())),
            Vec::new(),
        );
        let key = hull_mcp::SessionKey::host("fixture", ContentHash::sha256(b"fixture"));
        let abandoned = tokio_util::sync::CancellationToken::new();
        abandoned.cancel();
        let replacement = super::ConnectingHostMcp {
            abandon: Default::default(),
            done: Default::default(),
            started: tokio::time::Instant::now(),
        };
        runtime
            .inner
            .host_mcp
            .write()
            .unwrap()
            .connecting
            .insert(key.clone(), replacement);
        runtime
            .publish_host_mcp(
                key.clone(),
                false,
                &abandoned,
                Err(crate::HostMcpTestFailure::CouldNotConnect),
            )
            .await;
        let context = runtime.inner.host_mcp.read().unwrap();
        assert!(context.connecting.contains_key(&key));
    }
}
