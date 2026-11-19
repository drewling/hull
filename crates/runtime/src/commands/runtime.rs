use crate::{Runtime, RuntimeError};
use hull_core::ProjectId;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

impl Runtime {
    /// Discovers the project's command and skill shortcuts from the shared on-disk registry.
    ///
    /// The project root comes from the durable project record, so callers cannot accidentally
    /// discover commands for a different workspace than the selected project.
    ///
    /// # Errors
    /// Returns a Store or Runtime error if the project roster cannot be read.
    pub async fn command_registry(
        &self,
        project: ProjectId,
        user_root: Option<&Path>,
    ) -> Result<super::CommandRegistry, RuntimeError> {
        let roster = self.project_roster(project, 1).await?;
        let project_root = roster.project.root;
        Self::discover_command_registry(
            Some(project),
            Some(project_root),
            user_root.map(Path::to_path_buf),
            crate::skill_management::configuration_path(&self.inner.artifact_root),
            Arc::clone(&self.inner.skill_config_lock),
        )
        .await
    }

    /// Discovers user-level commands and skills without granting access to a project root.
    ///
    /// # Errors
    /// Returns an error if the discovery worker fails.
    pub async fn host_command_registry(
        &self,
        user_root: Option<&Path>,
    ) -> Result<super::CommandRegistry, RuntimeError> {
        Self::discover_command_registry(
            None,
            None,
            user_root.map(Path::to_path_buf),
            crate::skill_management::configuration_path(&self.inner.artifact_root),
            Arc::clone(&self.inner.skill_config_lock),
        )
        .await
    }

    async fn discover_command_registry(
        project: Option<ProjectId>,
        project_root: Option<PathBuf>,
        user_root: Option<PathBuf>,
        config_path: PathBuf,
        config_lock: Arc<Mutex<()>>,
    ) -> Result<super::CommandRegistry, RuntimeError> {
        tokio::task::spawn_blocking(move || {
            let _guard = config_lock
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let skills = crate::skill_management::configured_registry(
                &config_path,
                project,
                project_root.as_deref(),
                user_root.as_deref(),
            )?;
            Ok(super::CommandRegistry::discover(
                project_root.as_deref(),
                user_root.as_deref(),
                &skills,
            ))
        })
        .await
        .map_err(RuntimeError::CommandDiscoveryWorkerFailedCause)?
    }
}
