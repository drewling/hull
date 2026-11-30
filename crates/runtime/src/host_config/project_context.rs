use super::OpenHostRuntimeError;
use crate::runtime_error::RuntimeStoreFailure;
use crate::{Runtime, RuntimeError, ToolRegistration};
use hull_core::{ContentHash, ProjectId};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::Semaphore;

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

    /// Observes the selected project's canonical root before opening a host context.
    ///
    /// # Errors
    /// Returns the observed root failure, or Unknown if the project cannot be read.
    pub async fn observe_project_context_root(
        &self,
        project: ProjectId,
    ) -> Result<std::path::PathBuf, crate::RootHealth> {
        let roster = self
            .project_roster(project, 1)
            .await
            .map_err(|_| crate::RootHealth::Unknown)?;
        if roster.project.id != project {
            return Err(crate::RootHealth::Unknown);
        }
        crate::canonical_project_root(roster.project.root).await
    }

    /// Installs the context and rechecks the observed root before the host caches it.
    /// A false result means the root changed or could no longer be checked after registration.
    ///
    /// # Errors
    /// Returns the original registration error if the context cannot be installed.
    pub async fn register_observed_project_context(
        &self,
        data_dir: &Path,
        project: ProjectId,
        observed_root: &Path,
    ) -> Result<bool, OpenHostRuntimeError> {
        self.register_host_project_context(data_dir, project)
            .await?;
        Ok(self.observe_project_context_root(project).await.as_deref() == Ok(observed_root))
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
        // Keep one MCP startup or update in flight per project.
        let _registration = registration_gate
            .acquire()
            .await
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration))?;
        let root = self
            .pin_registered_project_root(project)
            .await
            .map_err(|error| match error {
                RuntimeError::ProjectRootChanged => {
                    OpenHostRuntimeError::ProjectRoot(std::io::Error::other(error))
                }
                RuntimeError::Store(RuntimeStoreFailure(error)) => {
                    OpenHostRuntimeError::data_open(error)
                }
                error => OpenHostRuntimeError::Runtime(error),
            })?
            .path()
            .to_path_buf();
        let existing_root = self
            .inner
            .project_host_contexts
            .read()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration))?
            .get(&project)
            .map(|existing| existing.root.clone());
        if let Some(existing_root) = existing_root {
            if existing_root == root {
                self.inner.routine_scheduler_changed.notify_one();
                return Ok(());
            }
            return Err(OpenHostRuntimeError::ProjectRoot(std::io::Error::other(
                "project host context is already bound to another root",
            )));
        }

        let tools = self.project_tools(project, &root, data_dir)?;

        let sessions = Vec::new();
        let mcp_startup_snapshot = crate::ProjectMcpStartupSnapshot::default();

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
            mcp_startup_snapshot,
        };
        let mut contexts =
            self.inner.project_host_contexts.write().map_err(|_| {
                OpenHostRuntimeError::Runtime(RuntimeError::InvalidToolRegistration)
            })?;
        contexts.insert(project, context);
        drop(contexts);
        self.inner.routine_scheduler_changed.notify_one();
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
            .map(|failures| failures.get(&Some(project)).cloned().unwrap_or_default())
            .map_err(|_| RuntimeError::StoreWorkerFailed)
    }

    /// Returns safe server metadata from the last successful project-context registration.
    /// `None` means no successful project-open observation; an empty snapshot is a successful
    /// observation with no configured entries. This is not live health.
    ///
    /// # Errors
    /// Returns an error if Runtime cannot read its project-context registry.
    pub fn project_mcp_startup_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<Option<crate::ProjectMcpStartupSnapshot>, RuntimeError> {
        self.inner
            .project_host_contexts
            .read()
            .map(|contexts| {
                contexts
                    .get(&project)
                    .map(|context| context.mcp_startup_snapshot.clone())
            })
            .map_err(|_| RuntimeError::StoreWorkerFailed)
    }

    pub(super) async fn project_context_registration_gate(
        &self,
        project: ProjectId,
    ) -> Arc<Semaphore> {
        let mut gates = self.inner.project_context_registration_gates.lock().await;
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(&project).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(Semaphore::new(1));
        gates.insert(project, Arc::downgrade(&gate));
        gate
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
        // Share only trusted built-ins, keeping one set of provider cooldowns across seats.
        let shared_web = ["web_search", "web_fetch"].map(|name| {
            self.inner
                .tools
                .get(&(None, name.to_owned()))
                .filter(|tool| matches!(tool.backend, crate::ToolBackend::BuiltinWeb(_)))
                .cloned()
        });
        let registrations = crate::tools::host_tool_registrations_with_user_root(
            project, root, data_dir, user_root, shared_web,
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
            let collision = self
                .inner
                .tools
                .get(&(None, name.clone()))
                .is_some_and(|host| {
                    if host.skill_user_root.is_some() && registration.skill_user_root.is_some() {
                        return false;
                    }
                    match (&host.backend, &registration.backend) {
                        (
                            crate::ToolBackend::BuiltinWeb(host),
                            crate::ToolBackend::BuiltinWeb(project),
                        ) => !Arc::ptr_eq(host, project),
                        _ => true,
                    }
                });
            if collision
                || name.trim().is_empty()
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
        Ok(tools)
    }
}
