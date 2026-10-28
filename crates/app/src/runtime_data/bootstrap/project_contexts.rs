use super::{HostProviderRouteSettings, Runtime};
use hull_core::ProjectId;
use hull_runtime::ShutdownMode;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Notify, RwLock};

#[derive(Clone)]
pub(super) struct ProjectRuntimeContext {
    pub project: ProjectId,
    pub runtime: Runtime,
    pub route_settings: HostProviderRouteSettings,
}

/// Runtime/tool contexts opened by this App host, keyed to their project identity.
pub(super) struct ProjectRuntimeContexts {
    data_dir: Option<PathBuf>,
    startup_project: ProjectId,
    root_runtime: Runtime,
    contexts: RwLock<HashMap<ProjectId, ProjectRuntimeContext>>,
    changed: Notify,
    closed: AtomicBool,
}

impl ProjectRuntimeContexts {
    pub fn new(
        data_dir: PathBuf,
        startup_project: ProjectId,
        runtime: Runtime,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        let mut contexts = HashMap::new();
        contexts.insert(
            startup_project,
            ProjectRuntimeContext {
                project: startup_project,
                runtime: runtime.clone(),
                route_settings,
            },
        );
        Self {
            data_dir: Some(data_dir),
            startup_project,
            root_runtime: runtime,
            contexts: RwLock::new(contexts),
            changed: Notify::new(),
            closed: AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    pub fn for_test(
        startup_project: ProjectId,
        runtime: Runtime,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        let mut contexts = HashMap::new();
        contexts.insert(
            startup_project,
            ProjectRuntimeContext {
                project: startup_project,
                runtime: runtime.clone(),
                route_settings,
            },
        );
        Self {
            data_dir: None,
            startup_project,
            root_runtime: runtime,
            contexts: RwLock::new(contexts),
            changed: Notify::new(),
            closed: AtomicBool::new(false),
        }
    }

    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }

    pub fn is_startup_project(&self, project: ProjectId) -> bool {
        self.startup_project == project
    }

    pub async fn ensure(&self, project: ProjectId) -> Result<ProjectRuntimeContext, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err("The Runtime host is shutting down.".to_owned());
        }
        if let Some(context) = self.contexts.read().await.get(&project).cloned() {
            return Ok(context);
        }
        let data_dir = self
            .data_dir
            .as_deref()
            .ok_or_else(|| "A project-scoped Runtime is unavailable.".to_owned())?;
        let roster = self
            .root_runtime
            .project_roster(project, 1)
            .await
            .map_err(|_| "The project could not be opened for agent work.".to_owned())?;
        let project_root = roster
            .project
            .root
            .ok_or_else(|| "This project has no trusted root for agent tools.".to_owned())?;
        let project_root = std::fs::canonicalize(project_root)
            .map_err(|_| "This project root is unavailable for agent tools.".to_owned())?;
        self.root_runtime
            .register_host_project_context(data_dir, project)
            .await
            .map_err(|_| "A project-scoped host context could not be registered.".to_owned())?;
        let verified_root = self
            .root_runtime
            .project_roster(project, 1)
            .await
            .ok()
            .and_then(|roster| roster.project.root)
            .and_then(|root| std::fs::canonicalize(root).ok());
        if verified_root.as_ref() != Some(&project_root) {
            return Err("The project root changed while its agent tools were opening.".to_owned());
        }
        let route_settings = self
            .contexts
            .read()
            .await
            .get(&self.startup_project)
            .map(|context| context.route_settings.clone())
            .unwrap_or_default();

        let context = ProjectRuntimeContext {
            project,
            runtime: self.root_runtime.clone(),
            route_settings,
        };
        let mut contexts = self.contexts.write().await;
        if self.closed.load(Ordering::SeqCst) {
            drop(contexts);
            return Err("The Runtime host is shutting down.".to_owned());
        }
        if let Some(existing) = contexts.get(&project).cloned() {
            drop(contexts);
            return Ok(existing);
        }
        contexts.insert(project, context.clone());
        drop(contexts);
        self.changed.notify_one();
        Ok(context)
    }

    pub async fn opened(&self) -> Vec<ProjectRuntimeContext> {
        self.contexts.read().await.values().cloned().collect()
    }

    pub fn changed(&self) -> &Notify {
        &self.changed
    }

    pub async fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = std::mem::take(&mut *self.contexts.write().await);
        let _ = self.root_runtime.shutdown(ShutdownMode::Drain).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CommandId;
    use hull_runtime::{RuntimeCommand, Store};

    #[tokio::test]
    async fn secondary_project_without_a_root_fails_closed() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let root = temp.path().join("startup-project");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let startup_project = ProjectId::new();
        let secondary_project = ProjectId::new();
        let runtime = Runtime::new_with_tools(
            Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        for (project, name, project_root) in [
            (startup_project, "Startup", Some(root)),
            (secondary_project, "Rootless", None),
        ] {
            runtime
                .submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: name.to_owned(),
                    root: project_root,
                })
                .await
                .unwrap();
        }
        let contexts = ProjectRuntimeContexts::new(
            data_dir,
            startup_project,
            runtime,
            HostProviderRouteSettings::default(),
        );

        let Err(error) = contexts.ensure(secondary_project).await else {
            panic!("rootless project unexpectedly opened for agent tools");
        };

        assert!(error.contains("no trusted root"));
        assert_eq!(contexts.opened().await.len(), 1);
        contexts.shutdown().await;
    }
}
