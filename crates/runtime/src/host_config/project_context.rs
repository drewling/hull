use super::OpenHostRuntimeError;
use crate::project_mcp_config::load_project_mcp_servers;
use crate::{Runtime, RuntimeError, ToolRegistration};
use hull_core::{ContentHash, ProjectId};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::{
    collections::HashMap,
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
        let _operation = self
            .begin_public_operation()
            .map_err(OpenHostRuntimeError::Runtime)?;
        let registration_gate = self.project_context_registration_gate(project).await;
        #[cfg(test)]
        let _registration = registration_gate.lock_and_observe_contention().await;
        #[cfg(not(test))]
        let _registration = registration_gate.lock.lock().await;
        let root = self.canonical_project_root(project).await?;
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
                user_root: self
                    .inner
                    .shell_environment
                    .as_ref()
                    .and_then(|env| env.user_root.clone()),
                scope: crate::hooks::HookScope::Project { root },
            },
            mcp_sessions: sessions,
        };
        let mut contexts =
            self.inner.project_host_contexts.write().map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
        contexts.insert(project, context);
        drop(contexts);
        self.deliver_pending_messages(Some(project));
        Ok(())
    }

    /// Returns the configured MCP servers that were skipped when this project opened.
    pub fn project_mcp_failures(
        &self,
        project: ProjectId,
    ) -> Result<Vec<crate::McpServerFailure>, RuntimeError> {
        self.inner
            .mcp_failures
            .read()
            .map(|failures| failures.get(&project).cloned().unwrap_or_default())
            .map_err(|_| RuntimeError::StoreWorkerFailed)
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
    ) -> Result<PathBuf, OpenHostRuntimeError> {
        let roster = self
            .project_roster(project, 1)
            .await
            .map_err(|error| match error {
                RuntimeError::Store(error) => OpenHostRuntimeError::Store(error),
                error => OpenHostRuntimeError::Runtime(error),
            })?;
        let stored_root = roster.project.root;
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
        let user_root = self
            .inner
            .shell_environment
            .as_ref()
            .and_then(|env| env.user_root.clone());
        let registrations = crate::tools::host_tool_registrations_with_user_root(
            project, root, data_dir, user_root,
        );
        for registration in registrations {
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
        if tools.iter().any(|(name, project_tool)| {
            self.inner
                .tools
                .get(&(None, name.clone()))
                .is_some_and(|host_tool| {
                    !matches!(
                        (&host_tool.backend, &project_tool.backend),
                        (
                            crate::ToolBackend::Skill { .. },
                            crate::ToolBackend::Skill { .. }
                        )
                    )
                })
        }) {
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
        let (servers, mut failures) = self
            .blocking_call(move || Ok(load_project_mcp_servers(project, &project_root)))
            .await
            .map_err(OpenHostRuntimeError::Runtime)?
            .map_err(OpenHostRuntimeError::McpConfig)?;
        let (connected, connection_failures) =
            crate::tools::connect_mcp_servers(servers, self.inner.shell_environment.as_ref()).await;
        failures.extend(connection_failures.into_iter().map(|(_, failure)| failure));
        let mut sessions = Vec::new();
        for entry in connected {
            let collision = entry.catalog.tools.iter().any(|schema| {
                matches!(
                    schema.name.as_str(),
                    "list_projects" | "answer_decision" | "project.list_dir"
                ) || self.inner.tools.contains_key(&(None, schema.name.clone()))
                    || self
                        .inner
                        .tools
                        .contains_key(&(Some(project), schema.name.clone()))
                    || tools.contains_key(&schema.name)
            });
            if collision {
                failures.push(crate::McpServerFailure {
                    server: entry.session.key().server().to_owned(),
                    reason: "tool name conflicts with another tool".into(),
                });
                crate::tools::close_logged(std::slice::from_ref(&entry.session)).await;
                continue;
            }
            for schema in entry.catalog.tools {
                let registration = ToolRegistration::mcp(
                    project,
                    entry.session.clone(),
                    entry.catalog.revision.clone(),
                    schema,
                );
                tools.insert(registration.schema().name.clone(), registration);
            }
            sessions.push(entry.session);
        }
        self.inner
            .mcp_failures
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .insert(project, failures);
        Ok(sessions)
    }
}
