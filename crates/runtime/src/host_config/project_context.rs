use super::OpenHostRuntimeError;
use crate::project_mcp_config::load_project_mcp_servers;
use crate::{Runtime, RuntimeError, ToolRegistration};
use hull_core::{ContentHash, ProjectId};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex as AsyncMutex;

pub(crate) struct ProjectContextRegistrationGate {
    lock: AsyncMutex<()>,
    #[cfg(test)]
    pub(super) contention_observed: std::sync::atomic::AtomicBool,
}

impl ProjectContextRegistrationGate {
    fn new() -> Self {
        Self {
            lock: AsyncMutex::new(()),
            #[cfg(test)]
            contention_observed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    async fn lock_and_observe_contention(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let mut lock = Box::pin(self.lock.lock());
        let mut observed_contention = false;
        std::future::poll_fn(
            |context| match std::future::Future::poll(lock.as_mut(), context) {
                std::task::Poll::Ready(guard) => std::task::Poll::Ready(guard),
                std::task::Poll::Pending => {
                    if !observed_contention {
                        self.contention_observed.store(true, Ordering::Release);
                        observed_contention = true;
                    }
                    std::task::Poll::Pending
                }
            },
        )
        .await
    }
}

impl Runtime {
    pub(super) fn set_host_project(&self, project: ProjectId) -> Result<(), RuntimeError> {
        let mut host_project = self
            .inner
            .host_project
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        *host_project = Some(project);
        Ok(())
    }

    /// Installs project-bound host tools and hooks after verifying the project's canonical Store
    /// root. Re-registering the same project and root is harmless; a changed root is rejected.
    ///
    /// # Errors
    /// Returns an error when the project has no trusted root, its configuration is invalid, or
    /// its context cannot be installed without colliding with an existing registration.
    pub async fn register_host_project_context(
        &self,
        data_dir: &Path,
        project: ProjectId,
    ) -> Result<(), OpenHostRuntimeError> {
        self.register_host_project_context_inner(data_dir, project, None)
            .await
    }

    /// Installs project-bound tools using `fallback_project_root` only when Store has no root.
    /// The fallback is not persisted, matching the legacy host opener's rootless-project behavior.
    ///
    /// # Errors
    /// Returns an error when neither Store nor the fallback provides a usable root, configuration
    /// is invalid, or the context cannot be installed without colliding with another registration.
    pub async fn register_host_project_context_with_fallback(
        &self,
        data_dir: &Path,
        project: ProjectId,
        fallback_project_root: &Path,
    ) -> Result<(), OpenHostRuntimeError> {
        self.register_host_project_context_inner(data_dir, project, Some(fallback_project_root))
            .await
    }

    async fn register_host_project_context_inner(
        &self,
        data_dir: &Path,
        project: ProjectId,
        fallback_project_root: Option<&Path>,
    ) -> Result<(), OpenHostRuntimeError> {
        let _operation = self
            .begin_public_operation()
            .map_err(OpenHostRuntimeError::Runtime)?;
        let registration_gate = self.project_context_registration_gate(project).await;
        #[cfg(test)]
        let _registration = registration_gate.lock_and_observe_contention().await;
        #[cfg(not(test))]
        let _registration = registration_gate.lock.lock().await;
        let root = self
            .canonical_project_root(project, fallback_project_root)
            .await?;
        let existing_root = self
            .inner
            .project_host_contexts
            .read()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration))?
            .get(&project)
            .map(|existing| existing.root.clone());
        if let Some(existing_root) = existing_root {
            if existing_root == root {
                return Ok(());
            }
            return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                "project host context is already bound to another root",
            )));
        }

        let mut tools = self.project_tools(project, &root, data_dir)?;

        let sessions = self
            .add_project_mcp_tools(project, &root, &mut tools)
            .await?;

        let context = crate::ProjectHostContext {
            root: root.clone(),
            tools,
            hooks: crate::hooks::HookConfigPaths {
                user_data_dir: data_dir.to_path_buf(),
                project_root: root,
            },
            mcp_sessions: sessions,
        };
        let mut contexts =
            self.inner.project_host_contexts.write().map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
        contexts.insert(project, context);
        Ok(())
    }

    pub(super) async fn project_context_registration_gate(
        &self,
        project: ProjectId,
    ) -> Arc<ProjectContextRegistrationGate> {
        let mut gates = self.inner.project_context_registration_gates.lock().await;
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(&project).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(ProjectContextRegistrationGate::new());
        gates.insert(project, Arc::downgrade(&gate));
        gate
    }

    async fn canonical_project_root(
        &self,
        project: ProjectId,
        fallback_project_root: Option<&Path>,
    ) -> Result<PathBuf, OpenHostRuntimeError> {
        let roster = self
            .project_roster(project, 1)
            .await
            .map_err(|error| match error {
                RuntimeError::Store(error) => OpenHostRuntimeError::Store(error),
                error => OpenHostRuntimeError::Runtime(error),
            })?;
        let stored_root = roster
            .project
            .root
            .or_else(|| fallback_project_root.map(Path::to_path_buf))
            .ok_or_else(|| {
                OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                    "project has no trusted root",
                ))
            })?;
        self.blocking_call(move || {
            let root = fs::canonicalize(stored_root).and_then(|root| {
                if root.is_dir() {
                    Ok(root)
                } else {
                    Err(std::io::Error::other("not a directory"))
                }
            });
            Ok(root)
        })
        .await
        .map_err(OpenHostRuntimeError::Runtime)?
        .map_err(OpenHostRuntimeError::ProjectRoot)
    }

    fn project_tools(
        &self,
        project: ProjectId,
        root: &Path,
        data_dir: &Path,
    ) -> Result<HashMap<String, ToolRegistration>, OpenHostRuntimeError> {
        let mut tools = HashMap::new();
        for registration in crate::host_tool_registrations(project, root, data_dir) {
            if registration
                .project_scope()
                .is_some_and(|registered_project| registered_project != project)
            {
                continue;
            }
            let schema = registration.schema();
            let name = schema.name.clone();
            let bytes = serde_json::to_vec(&schema.schema).map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
            if name.trim().is_empty()
                || schema.version == 0
                || schema.schema_hash != ContentHash::sha256(&bytes)
                || !schema.schema.is_object()
                || !crate::tool_schema::supported_host_tool_schema(&schema.schema)
                || tools.insert(name, registration).is_some()
            {
                return Err(OpenHostRuntimeError::Runtime(
                    RuntimeError::InvalidToolRegistration,
                ));
            }
        }
        if tools
            .keys()
            .any(|name| self.inner.tools.contains_key(&(None, name.clone())))
        {
            return Err(OpenHostRuntimeError::Runtime(
                RuntimeError::InvalidToolRegistration,
            ));
        }
        Ok(tools)
    }

    async fn add_project_mcp_tools(
        &self,
        project: ProjectId,
        root: &Path,
        tools: &mut HashMap<String, ToolRegistration>,
    ) -> Result<Vec<std::sync::Arc<crate::McpSession>>, OpenHostRuntimeError> {
        let project_root = root.to_path_buf();
        let servers = self
            .blocking_call(move || Ok(load_project_mcp_servers(project, &project_root)))
            .await
            .map_err(OpenHostRuntimeError::Runtime)?
            .map_err(OpenHostRuntimeError::McpConfig)?;
        let mut sessions = Vec::with_capacity(servers.len());
        let mut session_keys = HashSet::new();
        for registration in servers {
            if !session_keys.insert(registration.key.clone()) {
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            }
            let key = registration.key;
            let connection = match registration.transport {
                crate::McpTransportConfig::Stdio(server) => {
                    crate::McpSession::connect_stdio(
                        key,
                        server,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                }
                crate::McpTransportConfig::StreamableHttp {
                    endpoint,
                    bearer_token,
                } => {
                    crate::McpSession::connect_http(
                        key,
                        endpoint,
                        bearer_token,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                }
            };
            let session = if let Ok(session) = connection {
                std::sync::Arc::new(session)
            } else {
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            };
            let Ok(schemas) = session.discover_tools().await else {
                let _ = session.close().await;
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(RuntimeError::McpSetup));
            };
            let Ok(catalog_bytes) = serde_json::to_vec(&schemas) else {
                let _ = session.close().await;
                let _ = crate::close_mcp_sessions(&sessions).await;
                return Err(OpenHostRuntimeError::Runtime(
                    RuntimeError::InvalidToolRegistration,
                ));
            };
            let revision = ContentHash::sha256(&catalog_bytes);
            for schema in schemas {
                let registration =
                    ToolRegistration::mcp(project, session.clone(), revision.clone(), schema);
                let name = registration.schema().name.clone();
                if self.inner.tools.contains_key(&(None, name.clone())) || tools.contains_key(&name)
                {
                    let _ = session.close().await;
                    let _ = crate::close_mcp_sessions(&sessions).await;
                    return Err(OpenHostRuntimeError::Runtime(
                        RuntimeError::InvalidToolRegistration,
                    ));
                }
                tools.insert(name, registration);
            }
            sessions.push(session);
        }
        Ok(sessions)
    }
}
