use super::wake_consumer::runtime_diagnostics::{Severity, report_runtime_error};
use super::{HostProviderRouteSettings, Runtime};
use hull_core::ProjectId;
use hull_runtime::ShutdownMode;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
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
    archived_projects: RwLock<HashSet<ProjectId>>,
    recovery_paused_projects: RwLock<HashSet<ProjectId>>,
    changed: Notify,
    closed: AtomicBool,
    discovery_offset: AtomicUsize,
}

impl ProjectRuntimeContexts {
    const PROJECT_DISCOVERY_PAGE_SIZE: usize = 100;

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
            archived_projects: RwLock::new(HashSet::new()),
            recovery_paused_projects: RwLock::new(HashSet::new()),
            changed: Notify::new(),
            closed: AtomicBool::new(false),
            discovery_offset: AtomicUsize::new(0),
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
            archived_projects: RwLock::new(HashSet::new()),
            recovery_paused_projects: RwLock::new(HashSet::new()),
            changed: Notify::new(),
            closed: AtomicBool::new(false),
            discovery_offset: AtomicUsize::new(0),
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

    async fn record_reconciliation(&self, project: ProjectId, succeeded: bool) {
        let mut paused = self.recovery_paused_projects.write().await;
        if succeeded {
            paused.remove(&project);
        } else {
            paused.insert(project);
        }
    }

    /// Discovers paused projects and opens contexts only for projects with due work.
    ///
    /// Each call inspects one bounded page. Project-list offsets can shift while projects are
    /// archived or reordered, so the supervisor repeats complete sweeps and never treats one
    /// incomplete traversal as permanent coverage.
    pub async fn discover_due_projects(&self) -> HashSet<ProjectId> {
        let mut paused = self.archived_projects.read().await.clone();
        paused.extend(self.recovery_paused_projects.read().await.iter().copied());
        let Ok(now) = self.root_runtime.scheduler_now() else {
            tracing::warn!("could not read the project wake discovery clock");
            return paused;
        };
        let offset = self.discovery_offset.load(Ordering::Relaxed);
        let page = match self
            .root_runtime
            .list_projects(offset, Self::PROJECT_DISCOVERY_PAGE_SIZE)
            .await
        {
            Ok(page) => page,
            Err(error) => {
                report_runtime_error(
                    Severity::Warning,
                    None,
                    "project_wake_discovery_page",
                    &error,
                );
                self.discovery_offset.store(0, Ordering::Relaxed);
                return paused;
            }
        };
        let next_offset = page.next_offset.filter(|next| *next > offset).unwrap_or(0);
        if page.next_offset.is_some() && next_offset == 0 {
            tracing::error!(
                offset,
                "project discovery pagination stalled; restarting the sweep"
            );
        }
        self.discovery_offset.store(next_offset, Ordering::Relaxed);
        {
            let mut archived = self.archived_projects.write().await;
            for project in &page.projects {
                if project.archived_at.is_some() {
                    archived.insert(project.id);
                } else {
                    archived.remove(&project.id);
                }
            }
            paused.clone_from(&archived);
        }
        paused.extend(self.recovery_paused_projects.read().await.iter().copied());
        for project in page.projects {
            if project.archived_at.is_some() {
                paused.insert(project.id);
                continue;
            }
            let due = match self
                .root_runtime
                .pending_wakes_due_page(project.id, now, None, 1)
                .await
            {
                Ok(page) => !page.wakes.is_empty(),
                Err(error) => {
                    report_runtime_error(
                        Severity::Warning,
                        Some(project.id),
                        "project_wake_due_query",
                        &error,
                    );
                    false
                }
            };
            let recovery_pending = self
                .recovery_paused_projects
                .read()
                .await
                .contains(&project.id);
            if due || recovery_pending {
                match self.ensure(project.id).await {
                    Err(_) => {
                        self.record_reconciliation(project.id, false).await;
                        paused.insert(project.id);
                        tracing::error!(project = %project.id, operation = "project_context_open", "due project wakes are blocked because their project context could not open");
                    }
                    Ok(context) => {
                        if let Err(error) =
                            context.runtime.reconcile_startup(project.id, 10_000).await
                        {
                            self.record_reconciliation(project.id, false).await;
                            paused.insert(project.id);
                            report_runtime_error(
                                Severity::Error,
                                Some(project.id),
                                "wake_startup_reconciliation",
                                &error,
                            );
                        } else {
                            self.record_reconciliation(project.id, true).await;
                            paused.remove(&project.id);
                        }
                    }
                }
            }
        }
        paused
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

    #[tokio::test]
    async fn reconciliation_pause_survives_an_omitting_discovery_page() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let root = temp.path().join("project-root");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let startup_project = ProjectId::new();
        let runtime = Runtime::new_with_tools(
            Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        for index in 0..=ProjectRuntimeContexts::PROJECT_DISCOVERY_PAGE_SIZE {
            let project = if index == 0 {
                startup_project
            } else {
                ProjectId::new()
            };
            runtime
                .submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: format!("Project {index}"),
                    root: Some(root.clone()),
                })
                .await
                .unwrap();
        }
        let contexts = ProjectRuntimeContexts::for_test(
            startup_project,
            runtime.clone(),
            HostProviderRouteSettings::default(),
        );

        // Model a reconciliation failure for a project that is already open. The registry must
        // retain the gate when the next bounded project-list page does not include that project.
        let second_page = runtime
            .list_projects(ProjectRuntimeContexts::PROJECT_DISCOVERY_PAGE_SIZE, 1)
            .await
            .unwrap();
        let paused_project = second_page.projects[0].id;
        contexts.contexts.write().await.insert(
            paused_project,
            ProjectRuntimeContext {
                project: paused_project,
                runtime: runtime.clone(),
                route_settings: HostProviderRouteSettings::default(),
            },
        );
        contexts.record_reconciliation(paused_project, false).await;
        let first_page = runtime
            .list_projects(0, ProjectRuntimeContexts::PROJECT_DISCOVERY_PAGE_SIZE)
            .await
            .unwrap();
        assert!(
            !first_page
                .projects
                .iter()
                .any(|project| project.id == paused_project)
        );

        let paused = contexts.discover_due_projects().await;

        assert!(paused.contains(&paused_project));
        contexts.record_reconciliation(paused_project, true).await;
        assert!(
            !contexts
                .recovery_paused_projects
                .read()
                .await
                .contains(&paused_project)
        );
        contexts.shutdown().await;
    }
}
