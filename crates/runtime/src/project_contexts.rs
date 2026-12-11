use crate::{
    OpenHostRuntimeError, RootHealth, Runtime, RuntimeError, RuntimeStoreErrorKind, ShutdownMode,
};
use hull_core::ProjectId;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::sync::RwLock;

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
    /// The chosen folder cannot become this project's folder.
    FolderRejected,
    /// Another project already uses the chosen folder.
    FolderInUse,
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

/// Opens project contexts for one local host and remembers why a project could not open.
/// Whether a project is open is the Runtime's own record of its registered context.
pub struct ProjectRuntimeContexts {
    data_dir: Option<PathBuf>,
    root_runtime: Runtime,
    recovery_issues: RwLock<HashMap<ProjectId, ProjectRecoveryIssue>>,
    closed: AtomicBool,
}

impl ProjectRuntimeContexts {
    pub fn new(data_dir: Option<PathBuf>, runtime: Runtime) -> Self {
        Self {
            data_dir,
            root_runtime: runtime,
            recovery_issues: RwLock::new(HashMap::new()),
            closed: AtomicBool::new(false),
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
        if self.is_open(project) {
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
            Ok(true) => self.still_open(),
            Ok(false) | Err(OpenHostRuntimeError::ProjectRoot(_)) => {
                Err(ProjectRecoveryIssue::RootUnavailable)
            }
            Err(_) => Err(ProjectRecoveryIssue::ContextUnavailable),
        }
    }

    /// Shutdown may have started while the context was registering.
    fn still_open(&self) -> Result<(), ProjectRecoveryIssue> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProjectRecoveryIssue::ContextUnavailable);
        }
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

        if let Err(issue) = self.still_open() {
            self.recovery_issues.write().await.insert(project, issue);
            return ProjectRootRecoveryOutcome::CouldNotFinishRecovery;
        }
        self.record_reconciliation(project, None).await;
        ProjectRootRecoveryOutcome::Recovered
    }

    /// Points the project at a folder the user chose, then reopens it there.
    pub async fn locate_project_root(
        &self,
        project: ProjectId,
        folder: PathBuf,
    ) -> ProjectRootRecoveryOutcome {
        if let Err(error) = self
            .root_runtime
            .relocate_project_root(project, folder)
            .await
        {
            tracing::warn!(%project, %error, "could not locate the project folder");
            return match error {
                RuntimeError::InvalidProjectRoot => ProjectRootRecoveryOutcome::FolderRejected,
                RuntimeError::Store(failure)
                    if failure.direct_kind() == RuntimeStoreErrorKind::ProjectFolderNameTaken =>
                {
                    ProjectRootRecoveryOutcome::FolderRejected
                }
                RuntimeError::Store(failure)
                    if failure.direct_kind() == RuntimeStoreErrorKind::ProjectRootInUse =>
                {
                    ProjectRootRecoveryOutcome::FolderInUse
                }
                _ => ProjectRootRecoveryOutcome::CouldNotCheck,
            };
        }
        self.retry_project_root_recovery(project).await
    }

    /// Whether the project's tools and hooks are registered with the host Runtime.
    pub fn is_open(&self, project: ProjectId) -> bool {
        self.root_runtime.has_project_context(project)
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

    /// Opens a project with due work so its tools and hooks exist before dispatch.
    /// A project that cannot open stays paused with its recovery issue recorded.
    pub async fn open_for_due_work(&self, project: ProjectId) -> bool {
        if self.ensure(project).await.is_err() {
            tracing::error!(%project, operation = "project_context_open", "due project wakes are blocked because their project context could not open");
            return false;
        }
        self.record_reconciliation(project, None).await;
        true
    }

    pub async fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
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
        let contexts = ProjectRuntimeContexts::new(Some(data_dir), runtime);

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
        assert!(contexts.is_open(project));
        contexts.shutdown().await;
    }

    #[tokio::test]
    async fn locating_a_moved_folder_keeps_the_project_and_opens_files_there() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        // Canonical, so the saved roots compare equal on macOS where /var links to /private/var.
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let project_root = base.join("project");
        let other_root = base.join("other");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        std::fs::create_dir_all(&other_root).unwrap();
        let (project, other) = (ProjectId::new(), ProjectId::new());
        let runtime =
            open_project_free_host_runtime(&data_dir, scratch_shell_environment(&data_dir))
                .await
                .unwrap()
                .runtime;
        runtime
            .create_project(project, "Moved".to_owned(), project_root.clone())
            .await
            .unwrap();
        runtime
            .create_project(other, "Other".to_owned(), other_root.clone())
            .await
            .unwrap();
        runtime.pin_project_roots().await.unwrap();
        let moved_root = base.join("renamed");
        std::fs::rename(&project_root, &moved_root).unwrap();
        std::fs::write(moved_root.join("notes.txt"), "found").unwrap();
        let contexts = ProjectRuntimeContexts::new(Some(data_dir), runtime.clone());

        assert!(matches!(
            contexts
                .locate_project_root(project, other_root.clone())
                .await,
            ProjectRootRecoveryOutcome::FolderInUse
        ));
        assert!(matches!(
            contexts
                .locate_project_root(project, temp.path().join("missing"))
                .await,
            ProjectRootRecoveryOutcome::FolderRejected
        ));
        let roster = runtime.project_roster(project, 1).await.unwrap();
        assert_eq!(roster.project.root, project_root);

        assert!(matches!(
            contexts
                .locate_project_root(project, moved_root.clone())
                .await,
            ProjectRootRecoveryOutcome::Recovered
        ));
        let roster = runtime.project_roster(project, 1).await.unwrap();
        assert_eq!(roster.project.id, project);
        assert_eq!(roster.project.root, moved_root);
        assert!(contexts.is_open(project));
        let bound = runtime.bound_project_root(project).await.unwrap();
        #[cfg(unix)]
        {
            let relative = hull_core::ProjectRelativePath::new("notes.txt".to_owned()).unwrap();
            let (_, name) = bound.open_parent(&relative, false).unwrap();
            assert_eq!(name.to_str().unwrap(), "notes.txt");
        }
        #[cfg(windows)]
        assert_eq!(
            std::fs::read(bound.path().join("notes.txt")).unwrap(),
            b"found"
        );
        assert_eq!(bound.path(), moved_root);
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
        let contexts = ProjectRuntimeContexts::new(Some(data_dir), runtime);
        assert!(matches!(
            contexts.retry_project_root_recovery(project).await,
            ProjectRootRecoveryOutcome::StillUnavailable
        ));
        assert!(!contexts.is_open(project));
        contexts.shutdown().await;
    }
}
