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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectRecoveryIssue {
    MissingRoot,
    RootUnavailable,
    ContextUnavailable,
    StartupRecoveryPaused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectRootRecoveryOutcome {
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

    pub(crate) fn safe_message(self) -> &'static str {
        match self {
            Self::MissingRoot => {
                "The original project folder is missing. Restore it to resume work."
            }
            Self::RootUnavailable => {
                "The original project folder is unavailable. Restore it to resume work."
            }
            Self::ContextUnavailable => "This project is unavailable.",
            Self::StartupRecoveryPaused => "Hull is still getting this project ready.",
        }
    }

    pub(crate) fn wake_admission_message(self) -> &'static str {
        match self {
            Self::StartupRecoveryPaused => {
                "Hull is getting this project ready. Scheduled work is paused while Hull retries."
            }
            Self::MissingRoot | Self::RootUnavailable | Self::ContextUnavailable => {
                "This project is unavailable. Scheduled work is on hold."
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct ProjectRuntimeContext {
    pub project: ProjectId,
    pub runtime: Runtime,
    pub route_settings: HostProviderRouteSettings,
}

/// Runtime/tool contexts opened by this App host, keyed to their project identity.
pub(super) struct ProjectRuntimeContexts {
    data_dir: Option<PathBuf>,
    startup_project: Option<ProjectId>,
    legacy_rootless_project: Option<(ProjectId, PathBuf)>,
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
    const PROJECT_DISCOVERY_PAGE_SIZE: usize = 100;

    pub fn new(
        data_dir: PathBuf,
        startup_project: Option<ProjectId>,
        legacy_rootless_project: Option<(ProjectId, PathBuf)>,
        runtime: Runtime,
        route_settings: HostProviderRouteSettings,
    ) -> Self {
        let mut contexts = HashMap::new();
        if let Some(project) = startup_project {
            contexts.insert(
                project,
                ProjectRuntimeContext {
                    project,
                    runtime: runtime.clone(),
                    route_settings: route_settings.clone(),
                },
            );
        }
        Self {
            data_dir: Some(data_dir),
            startup_project,
            legacy_rootless_project,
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
                route_settings: route_settings.clone(),
            },
        );
        Self {
            data_dir: None,
            startup_project: Some(startup_project),
            legacy_rootless_project: None,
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

    pub fn is_startup_project(&self, project: ProjectId) -> bool {
        self.startup_project == Some(project)
    }

    pub async fn ensure(&self, project: ProjectId) -> Result<ProjectRuntimeContext, String> {
        match self.open_context(project).await {
            Ok(context) => Ok(context),
            Err(issue) => {
                self.recovery_issues.write().await.insert(project, issue);
                Err(issue.safe_message().to_owned())
            }
        }
    }

    async fn open_context(
        &self,
        project: ProjectId,
    ) -> Result<ProjectRuntimeContext, ProjectRecoveryIssue> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProjectRecoveryIssue::ContextUnavailable);
        }
        if let Some(context) = self.contexts.read().await.get(&project).cloned() {
            return Ok(context);
        }
        let data_dir = self
            .data_dir
            .as_deref()
            .ok_or(ProjectRecoveryIssue::ContextUnavailable)?;
        let roster = self
            .root_runtime
            .project_roster(project, 1)
            .await
            .map_err(|_| ProjectRecoveryIssue::ContextUnavailable)?;
        let fallback_root = if roster.project.root.is_none() {
            self.legacy_rootless_project
                .as_ref()
                .filter(|(saved_project, _)| *saved_project == project)
                .map(|(_, root)| root.as_path())
        } else {
            None
        };
        let project_root = roster
            .project
            .root
            .clone()
            .or_else(|| fallback_root.map(PathBuf::from))
            .ok_or(ProjectRecoveryIssue::MissingRoot)?;
        let project_root = canonical_project_root(project_root)
            .await
            .map_err(ProjectRecoveryIssue::from_root_health)?;
        let registration = match fallback_root {
            Some(fallback_root) => {
                self.root_runtime
                    .register_host_project_context_with_fallback(data_dir, project, fallback_root)
                    .await
            }
            None => {
                self.root_runtime
                    .register_host_project_context(data_dir, project)
                    .await
            }
        };
        match registration {
            Ok(()) => {}
            Err(hull_runtime::OpenHostRuntimeError::ProjectRoot(_)) => {
                return Err(ProjectRecoveryIssue::RootUnavailable);
            }
            Err(_) => return Err(ProjectRecoveryIssue::ContextUnavailable),
        }
        let verified_root = match self.root_runtime.project_roster(project, 1).await {
            Ok(roster) => match roster
                .project
                .root
                .or_else(|| fallback_root.map(PathBuf::from))
            {
                Some(root) => canonical_project_root(root).await.ok(),
                None => None,
            },
            Err(_) => None,
        };
        if verified_root.as_ref() != Some(&project_root) {
            return Err(ProjectRecoveryIssue::RootUnavailable);
        }
        let route_settings = self.route_settings.clone();

        let context = ProjectRuntimeContext {
            project,
            runtime: self.root_runtime.clone(),
            route_settings,
        };
        let mut contexts = self.contexts.write().await;
        if self.closed.load(Ordering::SeqCst) {
            drop(contexts);
            return Err(ProjectRecoveryIssue::ContextUnavailable);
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

    pub async fn recovery_issue(&self, project: ProjectId) -> Option<ProjectRecoveryIssue> {
        self.recovery_issues.read().await.get(&project).copied()
    }

    pub(crate) fn legacy_rootless_fallback_path(&self, project: ProjectId) -> Option<PathBuf> {
        self.legacy_rootless_project
            .as_ref()
            .filter(|(saved_project, _)| *saved_project == project)
            .map(|(_, root)| root.clone())
    }

    pub async fn retry_project_root_recovery(
        &self,
        project: ProjectId,
    ) -> ProjectRootRecoveryOutcome {
        if self.closed.load(Ordering::SeqCst) {
            return ProjectRootRecoveryOutcome::CouldNotCheck;
        }
        let roster = match self.root_runtime.project_roster(project, 1).await {
            Ok(roster) if roster.project.id == project => roster,
            Ok(_) | Err(_) => return ProjectRootRecoveryOutcome::CouldNotCheck,
        };
        let fallback_root = if roster.project.root.is_none() {
            self.legacy_rootless_project
                .as_ref()
                .filter(|(saved_project, _)| *saved_project == project)
                .map(|(_, root)| root.as_path())
        } else {
            None
        };
        let Some(root) = roster
            .project
            .root
            .clone()
            .or_else(|| fallback_root.map(PathBuf::from))
        else {
            self.record_reconciliation(project, Some(ProjectRecoveryIssue::MissingRoot))
                .await;
            return ProjectRootRecoveryOutcome::StillMissing;
        };
        match canonical_project_root(root).await {
            Ok(_) => {}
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
        }

        let Some(data_dir) = self.data_dir.as_deref() else {
            self.record_reconciliation(project, Some(ProjectRecoveryIssue::ContextUnavailable))
                .await;
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        };
        let registration = match fallback_root {
            Some(fallback_root) => {
                self.root_runtime
                    .register_host_project_context_with_fallback(data_dir, project, fallback_root)
                    .await
            }
            None => {
                self.root_runtime
                    .register_host_project_context(data_dir, project)
                    .await
            }
        };
        match registration {
            Ok(()) => {}
            Err(hull_runtime::OpenHostRuntimeError::ProjectRoot(_)) => {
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

        let Ok(context) = self.ensure(project).await else {
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        };
        if let Err(error) = context.runtime.reconcile_startup(project, 10_000).await {
            self.record_reconciliation(project, Some(ProjectRecoveryIssue::StartupRecoveryPaused))
                .await;
            report_runtime_error(
                Severity::Error,
                Some(project),
                "project_root_retry_reconciliation",
                &error,
            );
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        }
        self.record_reconciliation(project, None).await;
        ProjectRootRecoveryOutcome::Recovered
    }

    pub async fn opened(&self) -> Vec<ProjectRuntimeContext> {
        self.contexts.read().await.values().cloned().collect()
    }

    pub(super) async fn record_reconciliation(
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
        paused.extend(self.recovery_issues.read().await.keys().copied());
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
            let recovery_pending = self.recovery_issues.read().await.contains_key(&project.id);
            if due || recovery_pending {
                match self.ensure(project.id).await {
                    Err(_) => {
                        paused.insert(project.id);
                        tracing::error!(project = %project.id, operation = "project_context_open", "due project wakes are blocked because their project context could not open");
                    }
                    Ok(context) => {
                        if let Err(error) =
                            context.runtime.reconcile_startup(project.id, 10_000).await
                        {
                            self.record_reconciliation(
                                project.id,
                                Some(ProjectRecoveryIssue::StartupRecoveryPaused),
                            )
                            .await;
                            paused.insert(project.id);
                            report_runtime_error(
                                Severity::Error,
                                Some(project.id),
                                "wake_startup_reconciliation",
                                &error,
                            );
                        } else {
                            self.record_reconciliation(project.id, None).await;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RootHealth {
    Missing,
    Unavailable,
    Unknown,
}

pub(super) async fn canonical_project_root(root: PathBuf) -> Result<PathBuf, RootHealth> {
    tokio::task::spawn_blocking(move || {
        let canonical = match std::fs::canonicalize(root) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RootHealth::Missing);
            }
            Err(_) => return Err(RootHealth::Unavailable),
        };
        if !canonical.is_dir() || std::fs::read_dir(&canonical).is_err() {
            return Err(RootHealth::Unavailable);
        }
        Ok(canonical)
    })
    .await
    .map_err(|_| RootHealth::Unknown)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CommandId;
    use hull_runtime::{RuntimeCommand, Store};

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
        assert_eq!(
            ProjectRecoveryIssue::StartupRecoveryPaused.safe_message(),
            "Hull is still getting this project ready."
        );
        assert_eq!(
            ProjectRecoveryIssue::StartupRecoveryPaused.wake_admission_message(),
            "Hull is getting this project ready. Scheduled work is paused while Hull retries."
        );
    }

    #[tokio::test]
    async fn legacy_rootless_project_recovers_when_fallback_folder_returns() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let fallback_root = temp.path().join("legacy-project");
        std::fs::create_dir_all(&data_dir).unwrap();
        let project = ProjectId::new();
        let runtime = Runtime::new_with_tools(
            Store::open(data_dir.join("hull.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Legacy rootless project".to_owned(),
                root: None,
            })
            .await
            .unwrap();
        let contexts = ProjectRuntimeContexts::new(
            data_dir,
            None,
            Some((project, fallback_root.clone())),
            runtime,
            HostProviderRouteSettings::default(),
        );

        assert!(contexts.ensure(project).await.is_err());
        assert_eq!(
            contexts.recovery_issue(project).await,
            Some(ProjectRecoveryIssue::MissingRoot)
        );

        std::fs::create_dir_all(&fallback_root).unwrap();

        assert_eq!(
            contexts.retry_project_root_recovery(project).await,
            ProjectRootRecoveryOutcome::Recovered
        );
        assert_eq!(contexts.recovery_issue(project).await, None);
        assert_eq!(contexts.opened().await.len(), 1);
        contexts.shutdown().await;
    }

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
            (startup_project, "Startup", Some(root.clone())),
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
            Some(startup_project),
            Some((startup_project, root.clone())),
            runtime,
            HostProviderRouteSettings::default(),
        );

        let Err(error) = contexts.ensure(secondary_project).await else {
            panic!("rootless project unexpectedly opened for agent tools");
        };

        assert!(error.contains("original project folder is missing"));
        assert_eq!(
            contexts.recovery_issue(secondary_project).await,
            Some(ProjectRecoveryIssue::MissingRoot)
        );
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
        contexts
            .record_reconciliation(
                paused_project,
                Some(ProjectRecoveryIssue::StartupRecoveryPaused),
            )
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
