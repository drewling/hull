use super::OpenHostRuntimeError;
use crate::project_mcp_config::load_project_mcp_startup_data;
use crate::{Runtime, RuntimeError, ToolRegistration};
use hull_core::{ContentHash, ProjectId};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Notify;

pub(crate) struct ProjectContextRegistrationGate {
    // why: same-project registrations must serialize MCP startup without holding a mutex across awaits.
    registering: AtomicBool,
    released: Notify,
    #[cfg(test)]
    pub(super) contention_observed: AtomicBool,
}

impl ProjectContextRegistrationGate {
    fn new() -> Self {
        Self {
            registering: AtomicBool::new(false),
            released: Notify::new(),
            #[cfg(test)]
            contention_observed: AtomicBool::new(false),
        }
    }

    async fn reserve(&self) -> ProjectContextRegistrationReservation<'_> {
        #[cfg(test)]
        let mut observed_contention = false;
        loop {
            let notified = self.released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .registering
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return ProjectContextRegistrationReservation { gate: self };
            }
            #[cfg(test)]
            if !observed_contention {
                self.contention_observed.store(true, Ordering::Release);
                observed_contention = true;
            }
            notified.await;
        }
    }
}

struct ProjectContextRegistrationReservation<'a> {
    gate: &'a ProjectContextRegistrationGate,
}

impl Drop for ProjectContextRegistrationReservation<'_> {
    fn drop(&mut self) {
        self.gate.registering.store(false, Ordering::Release);
        self.gate.released.notify_one();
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
        let _registration = registration_gate.reserve().await;
        let root = self
            .pin_registered_project_root(project)
            .await
            .map_err(|error| match error {
                RuntimeError::ProjectRootChanged => {
                    OpenHostRuntimeError::ProjectRoot(std::io::Error::other(error))
                }
                RuntimeError::Store(error) => OpenHostRuntimeError::data_open(error),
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

        let mut tools = self.project_tools(project, &root, data_dir)?;

        let (sessions, mcp_startup_snapshot) = self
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
            .map(|failures| failures.get(&project).cloned().unwrap_or_default())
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
                .is_some_and(|host| match (&host.backend, &registration.backend) {
                    (crate::ToolBackend::Skill { .. }, crate::ToolBackend::Skill { .. }) => false,
                    (
                        crate::ToolBackend::BuiltinWeb(host),
                        crate::ToolBackend::BuiltinWeb(project),
                    ) => !Arc::ptr_eq(host, project),
                    _ => true,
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

    async fn add_project_mcp_tools(
        &self,
        project: ProjectId,
        root: &Path,
        tools: &mut HashMap<String, ToolRegistration>,
    ) -> Result<
        (
            Vec<std::sync::Arc<crate::McpSession>>,
            crate::ProjectMcpStartupSnapshot,
        ),
        OpenHostRuntimeError,
    > {
        let project_root = root.to_path_buf();
        let loaded = self
            .blocking_call(move || Ok(load_project_mcp_startup_data(project, &project_root)))
            .await
            .map_err(OpenHostRuntimeError::Runtime)?
            .map_err(OpenHostRuntimeError::McpConfig)?;
        let mut snapshot = loaded.snapshot;
        let mut failures = loaded.failures;
        let (connected, connection_failures) = crate::tools::connect_mcp_servers(
            loaded.registrations,
            self.inner.shell_environment.as_ref(),
        )
        .await;
        for (_, failure) in &connection_failures {
            set_project_mcp_startup_outcome(
                &mut snapshot,
                &failure.server,
                crate::ProjectMcpStartupOutcome::Skipped,
            );
        }
        failures.extend(connection_failures.into_iter().map(|(_, failure)| failure));
        let (sessions, registration_failures) = self
            .register_connected_mcp_tools(project, tools, connected, &mut snapshot)
            .await;
        failures.extend(registration_failures);
        self.inner
            .mcp_failures
            .write()
            .map_err(|_| OpenHostRuntimeError::Runtime(RuntimeError::StoreWorkerFailed))?
            .insert(project, failures);
        Ok((sessions, snapshot))
    }

    async fn register_connected_mcp_tools(
        &self,
        project: ProjectId,
        tools: &mut HashMap<String, ToolRegistration>,
        connected: Vec<crate::tools::ConnectedMcpServer>,
        snapshot: &mut crate::ProjectMcpStartupSnapshot,
    ) -> (
        Vec<std::sync::Arc<crate::McpSession>>,
        Vec<crate::McpServerFailure>,
    ) {
        let mut sessions = Vec::new();
        let mut failures = Vec::new();
        for entry in connected {
            let server = entry.session.key().server().to_owned();
            let collision = entry.catalog.tools.iter().any(|schema| {
                matches!(
                    schema.name.as_str(),
                    "list_projects"
                        | "answer_decision"
                        | "github_skill_install"
                        | "project.list_dir"
                        | "project.create_pod"
                        | "project.create_seat"
                        | "project.create_mission"
                        | "project.create_slice"
                        | "project.rename_seat"
                ) || self.inner.tools.contains_key(&(None, schema.name.clone()))
                    || self
                        .inner
                        .tools
                        .contains_key(&(Some(project), schema.name.clone()))
                    || tools.contains_key(&schema.name)
            });
            if collision {
                failures.push(crate::McpServerFailure {
                    server: server.clone(),
                    reason: "tool name conflicts with another tool".into(),
                });
                set_project_mcp_startup_outcome(
                    snapshot,
                    &server,
                    crate::ProjectMcpStartupOutcome::Skipped,
                );
                crate::tools::close_logged(std::slice::from_ref(&entry.session)).await;
                continue;
            }
            set_project_mcp_startup_outcome(
                snapshot,
                &server,
                crate::ProjectMcpStartupOutcome::Registered,
            );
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
        (sessions, failures)
    }
}

fn set_project_mcp_startup_outcome(
    snapshot: &mut crate::ProjectMcpStartupSnapshot,
    server: &str,
    outcome: crate::ProjectMcpStartupOutcome,
) {
    if let Some(entry) = snapshot
        .servers
        .iter_mut()
        .find(|entry| entry.name.as_deref() == Some(server))
    {
        entry.outcome = outcome;
    }
}
