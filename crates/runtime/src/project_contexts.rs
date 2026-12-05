use crate::{HostProviderRouteSettings, OpenHostRuntimeError, RootHealth, Runtime, ShutdownMode};
use hull_core::ProjectId;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::{Notify, RwLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectRecoveryIssue {
    MissingRoot,
    RootUnavailable,
    ContextUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectRootRecoveryOutcome {
    Recovered,
    StillMissing,
    StillUnavailable,
    CouldNotCheck,
    CouldNotFinishRecovery,
}

impl ProjectRecoveryIssue {
    fn from_root_health(health: RootHealth) -> Self {
        match health {
            RootHealth::Missing => Self::MissingRoot,
            RootHealth::Unavailable => Self::RootUnavailable,
            RootHealth::Unknown => Self::ContextUnavailable,
        }
    }

    pub fn safe_message(self) -> &'static str {
        match self {
            Self::MissingRoot => {
                "The original project folder is missing. Restore it to resume work."
            }
            Self::RootUnavailable => {
                "The original project folder is unavailable. Restore it to resume work."
            }
            Self::ContextUnavailable => "This project is unavailable.",
        }
    }

    pub fn wake_admission_message(self) -> &'static str {
        "This project is unavailable. Scheduled work is on hold."
    }
}

#[derive(Clone)]
pub struct ProjectRuntimeContext {
    pub project: ProjectId,
    pub route_settings: HostProviderRouteSettings,
}

/// Project contexts opened by one local host, keyed to their project identity.
pub struct ProjectRuntimeContexts {
    data_dir: Option<PathBuf>,
    route_settings: HostProviderRouteSettings,
    root_runtime: Runtime,
    contexts: RwLock<HashMap<ProjectId, ProjectRuntimeContext>>,
    archived_projects: RwLock<HashSet<ProjectId>>,
    recovery_issues: RwLock<HashMap<ProjectId, ProjectRecoveryIssue>>,
    changed: Notify,
    closed: AtomicBool,
    discovery_offset: AtomicUsize,
}

impl ProjectRuntimeContexts {
    #[cfg(test)]
    const PROJECT_DISCOVERY_PAGE_SIZE: usize = 100;

    pub fn new(
        data_dir: Option<PathBuf>,
        startup_project: Option<ProjectId>,
        runtime: Runtime,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        let mut contexts = HashMap::new();
        if let Some(project) = startup_project {
            contexts.insert(
                project,
                ProjectRuntimeContext {
                    project,
                    route_settings: route_settings.clone(),
                },
            );
        }
        Self {
            data_dir,
            route_settings,
            root_runtime: runtime,
            contexts: RwLock::new(contexts),
            archived_projects: RwLock::new(HashSet::new()),
            recovery_issues: RwLock::new(HashMap::new()),
            changed: Notify::new(),
            closed: AtomicBool::new(false),
            discovery_offset: AtomicUsize::new(0),
        }
    }

    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }

    /// Opens a project for host operations and records any recovery pause.
    ///
    /// # Errors
    /// Returns a user-safe reason when the project cannot be opened.
    pub async fn ensure(&self, project: ProjectId) -> Result<(), String> {
        match self.open_context(project).await {
            Ok(()) => Ok(()),
            Err(issue) => {
                self.recovery_issues.write().await.insert(project, issue);
                Err(issue.safe_message().to_owned())
            }
        }
    }

    /// Opens the project for agent work before reading its bounded seat snapshot.
    /// A recovery pause or unavailable lead does not prevent reading the project.
    ///
    /// # Errors
    /// Returns an error if the snapshot itself cannot be read within the seat limit.
    pub async fn load_project_seats(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<hull_core::SeatViewSnapshot, crate::RuntimeError> {
        match self.ensure(project).await {
            Ok(()) => {
                if let Err(error) = self.root_runtime.ensure_default_project_lead(project).await {
                    tracing::warn!(%project, %error, "project lead is unavailable after opening project");
                }
            }
            Err(error) => {
                tracing::warn!(%project, %error, "project agent context is unavailable; project remains readable but agent work is paused");
            }
        }
        self.root_runtime.seat_view_snapshot(project, limit).await
    }

    async fn open_context(&self, project: ProjectId) -> Result<(), ProjectRecoveryIssue> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProjectRecoveryIssue::ContextUnavailable);
        }
        if self.contexts.read().await.contains_key(&project) {
            return Ok(());
        }
        let data_dir = self
            .data_dir
            .as_deref()
            .ok_or(ProjectRecoveryIssue::ContextUnavailable)?;
        let project_root = self
            .root_runtime
            .observe_project_context_root(project)
            .await
            .map_err(ProjectRecoveryIssue::from_root_health)?;
        match self
            .root_runtime
            .register_observed_project_context(data_dir, project, &project_root)
            .await
        {
            Ok(true) => self.cache_registered_context(project).await,
            Ok(false) | Err(OpenHostRuntimeError::ProjectRoot(_)) => {
                Err(ProjectRecoveryIssue::RootUnavailable)
            }
            Err(_) => Err(ProjectRecoveryIssue::ContextUnavailable),
        }
    }

    async fn cache_registered_context(
        &self,
        project: ProjectId,
    ) -> Result<(), ProjectRecoveryIssue> {
        let route_settings = self.route_settings.clone();

        let context = ProjectRuntimeContext {
            project,
            route_settings,
        };
        let mut contexts = self.contexts.write().await;
        if self.closed.load(Ordering::SeqCst) {
            drop(contexts);
            return Err(ProjectRecoveryIssue::ContextUnavailable);
        }
        if contexts.contains_key(&project) {
            return Ok(());
        }
        contexts.insert(project, context);
        drop(contexts);
        self.changed.notify_one();
        Ok(())
    }

    pub async fn recovery_issue(&self, project: ProjectId) -> Option<ProjectRecoveryIssue> {
        self.recovery_issues.read().await.get(&project).copied()
    }

    pub async fn retry_project_root_recovery(
        &self,
        project: ProjectId,
    ) -> ProjectRootRecoveryOutcome {
        if self.closed.load(Ordering::SeqCst) {
            return ProjectRootRecoveryOutcome::CouldNotCheck;
        }
        let project_root = match self
            .root_runtime
            .observe_project_context_root(project)
            .await
        {
            Ok(root) => root,
            Err(RootHealth::Missing) => {
                self.record_reconciliation(project, Some(ProjectRecoveryIssue::MissingRoot))
                    .await;
                return ProjectRootRecoveryOutcome::StillMissing;
            }
            Err(RootHealth::Unavailable) => {
                self.record_reconciliation(project, Some(ProjectRecoveryIssue::RootUnavailable))
                    .await;
                return ProjectRootRecoveryOutcome::StillUnavailable;
            }
            Err(RootHealth::Unknown) => return ProjectRootRecoveryOutcome::CouldNotCheck,
        };

        let Some(data_dir) = self.data_dir.as_deref() else {
            self.record_reconciliation(project, Some(ProjectRecoveryIssue::ContextUnavailable))
                .await;
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        };
        if self
            .root_runtime
            .restore_unpinned_project_root(project, &project_root)
            .await
            .is_err()
        {
            self.record_reconciliation(project, Some(ProjectRecoveryIssue::RootUnavailable))
                .await;
            return ProjectRootRecoveryOutcome::StillUnavailable;
        }
        let registration = self
            .root_runtime
            .register_observed_project_context(data_dir, project, &project_root)
            .await;
        match registration {
            Ok(true) => {}
            Ok(false) => {
                self.record_reconciliation(project, Some(ProjectRecoveryIssue::RootUnavailable))
                    .await;
                return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
            }
            Err(OpenHostRuntimeError::ProjectRoot(_)) => {
                self.record_reconciliation(project, Some(ProjectRecoveryIssue::RootUnavailable))
                    .await;
                return ProjectRootRecoveryOutcome::StillUnavailable;
            }
            Err(_) => {
                self.record_reconciliation(project, Some(ProjectRecoveryIssue::ContextUnavailable))
                    .await;
                return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
            }
        }

        if let Err(issue) = self.cache_registered_context(project).await {
            self.recovery_issues.write().await.insert(project, issue);
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        }
        self.record_reconciliation(project, None).await;
        ProjectRootRecoveryOutcome::Recovered
    }

    pub async fn opened(&self) -> Vec<ProjectRuntimeContext> {
        self.contexts.read().await.values().cloned().collect()
    }

    pub async fn record_reconciliation(
        &self,
        project: ProjectId,
        issue: Option<ProjectRecoveryIssue>,
    ) {
        let mut issues = self.recovery_issues.write().await;
        if let Some(issue) = issue {
            issues.insert(project, issue);
        } else {
            issues.remove(&project);
        }
    }

    /// Discovers paused projects and opens contexts only for projects with due work.
    ///
    /// Each call inspects one bounded page. Project-list offsets can shift while projects are
    /// archived or reordered, so the supervisor repeats complete sweeps and never treats one
    /// incomplete traversal as permanent coverage.
    pub async fn discover_due_projects(&self) -> HashSet<ProjectId> {
        let mut paused = self.archived_projects.read().await.clone();
        paused.extend(self.recovery_issues.read().await.keys().copied());
        let now = hull_core::Timestamp::now();
        let offset = self.discovery_offset.load(Ordering::Relaxed);
        let page = match self.root_runtime.wake_discovery_page(offset).await {
            Ok(page) => page,
            Err(error) => {
                crate::wake_diagnostics::report_runtime_error(
                    crate::wake_diagnostics::Severity::Warning,
                    None,
                    "project_wake_discovery_page",
                    &error,
                );
                self.discovery_offset.store(0, Ordering::Relaxed);
                return paused;
            }
        };
        self.discovery_offset
            .store(page.next_offset.unwrap_or(0), Ordering::Relaxed);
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
        paused.extend(self.recovery_issues.read().await.keys().copied());
        for project in page.projects {
            if project.archived_at.is_some() {
                paused.insert(project.id);
                continue;
            }
            let due = self
                .root_runtime
                .project_has_due_wakes(project.id, now)
                .await;
            let recovery_pending = self.recovery_issues.read().await.contains_key(&project.id);
            if due || recovery_pending {
                match self.ensure(project.id).await {
                    Err(_) => {
                        paused.insert(project.id);
                        tracing::error!(project = %project.id, operation = "project_context_open", "due project wakes are blocked because their project context could not open");
                    }
                    Ok(_) => {
                        self.record_reconciliation(project.id, None).await;
                        paused.remove(&project.id);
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
        drop(std::mem::take(&mut *self.contexts.write().await));
        if self
            .root_runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .is_err()
        {
            tracing::warn!("Could not drain the root runtime during shutdown");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ShellEnvironment, open_project_free_host_runtime};

    fn scratch_shell_environment(data_dir: &std::path::Path) -> ShellEnvironment {
        ShellEnvironment {
            values: vec![
                ("HOME".into(), data_dir.as_os_str().to_owned()),
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("SHELL".into(), "/bin/sh".into()),
            ],
            user_root: Some(data_dir.to_path_buf()),
        }
    }

    #[test]
    fn context_unavailable_uses_plain_project_language() {
        assert_eq!(
            ProjectRecoveryIssue::ContextUnavailable.safe_message(),
            "This project is unavailable."
        );
    }

    #[test]
    fn project_recovery_messages_use_the_approved_plain_language() {
        assert_eq!(
            ProjectRecoveryIssue::MissingRoot.wake_admission_message(),
            "This project is unavailable. Scheduled work is on hold."
        );
    }

    #[tokio::test]
    async fn project_recovers_when_its_deleted_folder_returns() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let project_root = temp.path().join("project");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        let project = ProjectId::new();
        let environment = scratch_shell_environment(&data_dir);
        let runtime = open_project_free_host_runtime(&data_dir, environment)
            .await
            .unwrap()
            .runtime;
        runtime
            .create_project(project, "Moved project".to_owned(), project_root.clone())
            .await
            .unwrap();
        let moved_root = temp.path().join("moved-project");
        std::fs::rename(&project_root, &moved_root).unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let runtime =
            open_project_free_host_runtime(&data_dir, scratch_shell_environment(&data_dir))
                .await
                .unwrap()
                .runtime;
        let contexts = ProjectRuntimeContexts::new(
            Some(data_dir),
            None,
            runtime,
            HostProviderRouteSettings::default(),
        );

        assert!(contexts.ensure(project).await.is_err());
        assert_eq!(
            contexts.recovery_issue(project).await,
            Some(ProjectRecoveryIssue::MissingRoot)
        );

        std::fs::rename(&moved_root, &project_root).unwrap();
        assert!(
            contexts.ensure(project).await.is_err(),
            "restoration alone must not rebind the root"
        );

        assert!(matches!(
            contexts.retry_project_root_recovery(project).await,
            ProjectRootRecoveryOutcome::Recovered
        ));
        assert_eq!(contexts.recovery_issue(project).await, None);
        assert_eq!(contexts.opened().await.len(), 1);
        contexts.shutdown().await;
    }

    #[tokio::test]
    async fn explicit_retry_does_not_rebind_an_existing_root_to_a_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let project_root = temp.path().join("project");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        let project = ProjectId::new();
        let runtime =
            open_project_free_host_runtime(&data_dir, scratch_shell_environment(&data_dir))
                .await
                .unwrap()
                .runtime;
        runtime
            .create_project(project, "Project".to_owned(), project_root.clone())
            .await
            .unwrap();
        runtime.pin_project_roots().await.unwrap();
        std::fs::rename(&project_root, temp.path().join("original")).unwrap();
        std::fs::create_dir(&project_root).unwrap();
        let contexts = ProjectRuntimeContexts::new(
            Some(data_dir),
            None,
            runtime,
            HostProviderRouteSettings::default(),
        );
        assert!(matches!(
            contexts.retry_project_root_recovery(project).await,
            ProjectRootRecoveryOutcome::StillUnavailable
        ));
        assert!(contexts.opened().await.is_empty());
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
        let environment = scratch_shell_environment(&data_dir);
        let runtime = open_project_free_host_runtime(&data_dir, environment)
            .await
            .unwrap()
            .runtime;
        for index in 0..=ProjectRuntimeContexts::PROJECT_DISCOVERY_PAGE_SIZE {
            let project = if index == 0 {
                startup_project
            } else {
                ProjectId::new()
            };
            let project_root = root.join(format!("project-{index}"));
            std::fs::create_dir_all(&project_root).unwrap();
            runtime
                .create_project(project, format!("Project {index}"), project_root)
                .await
                .unwrap();
        }
        let contexts = ProjectRuntimeContexts::new(
            None,
            Some(startup_project),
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
                route_settings: HostProviderRouteSettings::default(),
            },
        );
        contexts
            .record_reconciliation(paused_project, Some(ProjectRecoveryIssue::RootUnavailable))
            .await;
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
        assert!(
            !contexts
                .discover_due_projects()
                .await
                .contains(&paused_project),
            "the later bounded page must revisit and clear this project's recovery pause"
        );
        assert_eq!(contexts.recovery_issue(paused_project).await, None);
        contexts.shutdown().await;
    }
}
