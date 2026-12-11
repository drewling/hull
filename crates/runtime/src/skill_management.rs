//! Persistent custom skill sources and exact-definition management.

mod discovery;
mod github;
mod storage;

#[cfg(not(windows))]
use crate::project_file_write::{
    ProjectFileWriteError, atomic_replace_project_file, resolve_project_mutation_target,
};
use crate::{
    Runtime, RuntimeError,
    skills::{
        LoadedSkill, SkillDefinitionIdentity, SkillDiagnostic, SkillMetadata, SkillRegistry,
        SkillScope, SkillSourceId, discovery::GitHubSkillInstallation,
    },
};
use discovery::{discover_registry, snapshot};
#[cfg(not(windows))]
use hull_core::ProjectRelativePath;
use hull_core::{ContentHash, ProjectId};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
pub(crate) use storage::configuration_path;
use storage::{
    current_definition_revision, mutate_configuration, read_configuration,
    validate_exact_skill_path, validate_selected_root,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SkillSourceScope {
    User,
    Project(ProjectId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillSourceKind {
    Fixed,
    Custom,
    BuiltIn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillSourceAvailability {
    Available,
    Missing,
    Incomplete,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillSourceView {
    pub id: SkillSourceId,
    pub scope: Option<SkillSourceScope>,
    pub path: Option<PathBuf>,
    pub kind: SkillSourceKind,
    pub availability: SkillSourceAvailability,
    pub can_unregister: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillDefinitionStatus {
    Active,
    Shadowed,
    Disabled,
    Indeterminate,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "These snapshot flags represent independent permissions and promotion state."
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillDefinitionView {
    pub identity: SkillDefinitionIdentity,
    pub source_id: SkillSourceId,
    pub name: String,
    pub description: String,
    pub status: SkillDefinitionStatus,
    pub revision: Option<ContentHash>,
    /// The current effective definition with this name, when discovery is complete.
    pub effective_same_name: Option<SkillDefinitionIdentity>,
    pub shadowed_by: Option<SkillSourceId>,
    /// Existing source that would shadow this disabled definition if it were enabled.
    pub shadowed_by_if_enabled: Option<SkillSourceId>,
    /// Whether this disabled definition would become effective if enabled.
    pub would_be_active: bool,
    pub can_delete: bool,
    pub can_disable: bool,
    /// Set when Hull installed this definition's directory from GitHub.
    pub github: Option<GitHubSkillInstallation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillManagementSnapshot {
    pub sources: Vec<SkillSourceView>,
    pub definitions: Vec<SkillDefinitionView>,
    pub diagnostics: Vec<SkillDiagnostic>,
    pub discovery_complete: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct SkillConfiguration {
    #[serde(default)]
    sources: Vec<RegisteredSource>,
    #[serde(default)]
    disabled: Vec<SkillDefinitionIdentity>,
    #[serde(default)]
    github_installs: Vec<GitHubSkillInstallation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct RegisteredSource {
    id: SkillSourceId,
    scope: SkillSourceScope,
    canonical_root: PathBuf,
}

impl Runtime {
    /// Returns all visible file-backed and built-in skill definitions for a project context.
    pub async fn skill_management_snapshot(
        &self,
        project: Option<ProjectId>,
    ) -> Result<SkillManagementSnapshot, RuntimeError> {
        let project_root = match project {
            Some(project) => Some(self.project_roster(project, 1).await?.project.root),
            None => None,
        };
        let user_root = self
            .inner
            .shell_environment
            .as_ref()
            .and_then(crate::ShellEnvironment::user_root)
            .map(Path::to_path_buf);
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration = read_configuration(&config_path)?;
            Ok(snapshot(
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            ))
        })
        .await
    }

    /// Reads the exact current definition, including a disabled or shadowed file definition.
    pub async fn read_skill_definition(
        &self,
        project: Option<ProjectId>,
        identity: SkillDefinitionIdentity,
        expected_revision: Option<ContentHash>,
    ) -> Result<LoadedSkill, RuntimeError> {
        let (project_root, user_root) = self.management_roots(project).await?;
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration = read_configuration(&config_path)?;
            let registry = discover_registry(
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            );
            let metadata =
                validate_definition_revision(&registry, &identity, expected_revision.as_ref())?;
            let body = match &identity {
                SkillDefinitionIdentity::BuiltIn { key } => crate::skills::builtin_skill_body(key)
                    .ok_or_else(|| RuntimeError::SkillDefinitionChanged(identity_path(&identity)))?
                    .to_owned(),
                SkillDefinitionIdentity::File { canonical_path, .. } => {
                    let revision = expected_revision.as_ref().ok_or_else(|| {
                        RuntimeError::SkillDefinitionChanged(canonical_path.clone())
                    })?;
                    read_exact_file_body(canonical_path, &metadata.name, revision)?
                }
            };
            Ok(LoadedSkill {
                metadata: metadata.clone(),
                body,
            })
        })
        .await
    }

    /// Revalidates a file definition before returning its current path for Finder reveal.
    /// The path reflects this check; another process can change it before Finder opens it.
    pub async fn skill_definition_reveal_path(
        &self,
        project: Option<ProjectId>,
        identity: SkillDefinitionIdentity,
        expected_revision: Option<ContentHash>,
    ) -> Result<PathBuf, RuntimeError> {
        let (project_root, user_root) = self.management_roots(project).await?;
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration = read_configuration(&config_path)?;
            let registry = discover_registry(
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            );
            validate_definition_revision(&registry, &identity, expected_revision.as_ref())?;
            let SkillDefinitionIdentity::File { canonical_path, .. } = identity else {
                return Err(RuntimeError::SkillDefinitionUnavailable);
            };
            let revision = expected_revision
                .as_ref()
                .ok_or_else(|| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
            let source_root = skill_source_root(&canonical_path)?;
            validate_exact_skill_path(source_root, &canonical_path)?;
            if current_definition_revision(&canonical_path)? != *revision {
                return Err(RuntimeError::SkillDefinitionChanged(canonical_path));
            }
            validate_exact_skill_path(source_root, &canonical_path)?;
            Ok(canonical_path)
        })
        .await
    }

    /// Registers an existing skills root without copying or moving its files.
    pub async fn register_skill_source(
        &self,
        scope: SkillSourceScope,
        selected_root: &Path,
    ) -> Result<SkillSourceView, RuntimeError> {
        let project_root = match scope {
            SkillSourceScope::Project(project) => {
                Some(self.project_roster(project, 1).await?.project.root)
            }
            SkillSourceScope::User => None,
        };
        let path = selected_root.to_path_buf();
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let canonical_root = validate_selected_root(&path)?;
            if project_root
                .as_deref()
                .is_some_and(|root| hull_store::validate_project_root(root).is_err())
            {
                return Err(RuntimeError::ProjectRootChanged);
            }
            mutate_configuration::<SkillConfiguration, _, _>(&config_path, |configuration| {
                if configuration
                    .sources
                    .iter()
                    .any(|source| source.scope == scope && source.canonical_root == canonical_root)
                {
                    return Err(RuntimeError::SkillSourceConflict(canonical_root.clone()));
                }
                let id = SkillSourceId(format!("custom:{}", uuid::Uuid::now_v7()));
                configuration.sources.push(RegisteredSource {
                    id: id.clone(),
                    scope,
                    canonical_root: canonical_root.clone(),
                });
                Ok((
                    SkillSourceView {
                        id,
                        scope: Some(scope),
                        path: Some(canonical_root),
                        kind: SkillSourceKind::Custom,
                        availability: SkillSourceAvailability::Available,
                        can_unregister: true,
                    },
                    true,
                ))
            })
        })
        .await
    }

    /// The user-scope skill folders registered on this Mac.
    pub(crate) async fn user_skill_folders(&self) -> Result<Vec<PathBuf>, RuntimeError> {
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration: SkillConfiguration = read_configuration(&config_path)?;
            Ok(configuration
                .sources
                .into_iter()
                .filter(|source| source.scope == SkillSourceScope::User)
                .map(|source| source.canonical_root)
                .collect())
        })
        .await
    }

    /// Removes a source registration and its disable settings, but never its files.
    pub async fn unregister_skill_source(
        &self,
        source_id: SkillSourceId,
    ) -> Result<(), RuntimeError> {
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            mutate_configuration::<SkillConfiguration, _, _>(&config_path, |configuration| {
                let index = configuration
                    .sources
                    .iter()
                    .position(|source| source.id == source_id)
                    .ok_or(RuntimeError::SkillSourceNotFound)?;
                configuration.sources.remove(index);
                configuration.disabled.retain(|identity| match identity {
                    SkillDefinitionIdentity::File { source_id: id, .. } => id != &source_id,
                    SkillDefinitionIdentity::BuiltIn { .. } => true,
                });
                Ok(((), true))
            })
        })
        .await
    }

    /// Enables or disables the exact definition represented by a fresh snapshot.
    pub async fn set_skill_definition_enabled(
        &self,
        project: Option<ProjectId>,
        identity: SkillDefinitionIdentity,
        expected_revision: Option<ContentHash>,
        enabled: bool,
    ) -> Result<(), RuntimeError> {
        let (project_root, user_root) = self.management_roots(project).await?;
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            mutate_configuration::<SkillConfiguration, _, _>(&config_path, |configuration| {
                let registry = discover_registry(
                    project,
                    project_root.as_deref(),
                    user_root.as_deref(),
                    configuration,
                );
                validate_definition_revision(&registry, &identity, expected_revision.as_ref())?;
                let was_disabled = configuration.disabled.contains(&identity);
                let changed = was_disabled != !enabled;
                if enabled {
                    configuration.disabled.retain(|item| item != &identity);
                } else if !was_disabled {
                    configuration.disabled.push(identity);
                }
                Ok(((), changed))
            })
        })
        .await
    }

    /// Deletes only the confirmed exact `SKILL.md`; the containing directory and resources remain.
    pub async fn delete_skill_definition(
        &self,
        project: Option<ProjectId>,
        identity: SkillDefinitionIdentity,
        expected_revision: Option<ContentHash>,
    ) -> Result<(), RuntimeError> {
        let (project_root, user_root) = self.management_roots(project).await?;
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration = read_configuration(&config_path)?;
            let registry = discover_registry(
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            );
            let metadata =
                validate_definition_revision(&registry, &identity, expected_revision.as_ref())?;
            if metadata.scope == SkillScope::BuiltIn {
                return Err(RuntimeError::SkillDefinitionUnavailable);
            }
            let SkillDefinitionIdentity::File { canonical_path, .. } = identity else {
                return Err(RuntimeError::SkillDefinitionUnavailable);
            };
            delete_exact_skill_file(&canonical_path, expected_revision.as_ref())
        })
        .await
    }

    async fn management_roots(
        &self,
        project: Option<ProjectId>,
    ) -> Result<(Option<PathBuf>, Option<PathBuf>), RuntimeError> {
        let project_root = match project {
            Some(project) => Some(self.project_roster(project, 1).await?.project.root),
            None => None,
        };
        let user_root = self
            .inner
            .shell_environment
            .as_ref()
            .and_then(crate::ShellEnvironment::user_root)
            .map(Path::to_path_buf);
        Ok((project_root, user_root))
    }
}

#[cfg(windows)]
fn delete_exact_skill_file(
    path: &Path,
    expected_revision: Option<&ContentHash>,
) -> Result<(), RuntimeError> {
    let expected = expected_revision
        .ok_or_else(|| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    storage::delete_windows_skill_definition(skill_source_root(path)?, path, expected)
}

#[cfg(not(windows))]
fn delete_exact_skill_file(
    path: &Path,
    expected_revision: Option<&ContentHash>,
) -> Result<(), RuntimeError> {
    let source_root = skill_source_root(path)?;
    validate_exact_skill_path(source_root, path)?;
    let changed = || RuntimeError::SkillDefinitionChanged(path.to_path_buf());
    let target = resolve_project_mutation_target(source_root, &path.to_string_lossy(), false)
        .map_err(|_| changed())?;
    if target.absolute_path != path {
        return Err(changed());
    }
    atomic_replace_project_file::<&[u8]>(&target, expected_revision, None)
        .map(|_| ())
        .map_err(|error| match error {
            ProjectFileWriteError::InvalidPath | ProjectFileWriteError::Conflict => changed(),
            ProjectFileWriteError::Io => RuntimeError::SkillDefinitionIo(std::io::Error::other(
                "exact skill file deletion failed",
            )),
            ProjectFileWriteError::UnsupportedPlatform => {
                RuntimeError::SkillDefinitionIo(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "exact skill file deletion is unavailable on this platform",
                ))
            }
        })
}

fn skill_source_root(path: &Path) -> Result<&Path, RuntimeError> {
    path.parent()
        .and_then(Path::parent)
        .ok_or_else(|| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))
}

fn read_exact_file_body(
    path: &Path,
    expected_name: &str,
    expected_revision: &ContentHash,
) -> Result<String, RuntimeError> {
    let source_root = skill_source_root(path)?;
    #[cfg(windows)]
    let file = storage::open_windows_skill_definition(source_root, path)?;
    #[cfg(not(windows))]
    let file = {
        validate_exact_skill_path(source_root, path)?;
        let relative = path
            .strip_prefix(source_root)
            .ok()
            .and_then(Path::to_str)
            .and_then(|relative| ProjectRelativePath::new(relative).ok())
            .ok_or_else(|| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
        crate::open_project_file(source_root, &relative)
            .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?
    };
    let mut bytes = Vec::new();
    file.take((crate::MAX_PROJECT_FILE_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| {
            RuntimeError::SkillDefinitionIo(std::io::Error::other("exact skill file read failed"))
        })?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES
        || &ContentHash::sha256(&bytes) != expected_revision
    {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    let content = String::from_utf8(bytes)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    let body = crate::skills::parse_skill_body(&content, expected_name)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if current_definition_revision(path)? != *expected_revision {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    validate_exact_skill_path(source_root, path)?;
    Ok(body)
}

fn validate_definition_revision<'a>(
    registry: &'a SkillRegistry,
    identity: &SkillDefinitionIdentity,
    revision: Option<&ContentHash>,
) -> Result<&'a SkillMetadata, RuntimeError> {
    let metadata = registry
        .definitions()
        .iter()
        .find(|metadata| metadata.identity() == *identity)
        .ok_or_else(|| RuntimeError::SkillDefinitionChanged(identity_path(identity)))?;
    if metadata.definition_hash.as_ref() != revision {
        return Err(RuntimeError::SkillDefinitionChanged(identity_path(
            identity,
        )));
    }
    if let SkillDefinitionIdentity::File { canonical_path, .. } = identity {
        let root = canonical_path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
        validate_exact_skill_path(root, canonical_path)
            .map_err(|_| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
        let expected_revision =
            revision.ok_or_else(|| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
        if current_definition_revision(canonical_path)? != *expected_revision {
            return Err(RuntimeError::SkillDefinitionChanged(canonical_path.clone()));
        }
        validate_exact_skill_path(root, canonical_path)
            .map_err(|_| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
    }
    Ok(metadata)
}

fn identity_path(identity: &SkillDefinitionIdentity) -> PathBuf {
    match identity {
        SkillDefinitionIdentity::File { canonical_path, .. } => canonical_path.clone(),
        SkillDefinitionIdentity::BuiltIn { key } => PathBuf::from(format!("hull:skill/{key}")),
    }
}

pub(crate) fn configured_registry(
    config_path: &Path,
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
) -> Result<SkillRegistry, RuntimeError> {
    let configuration = read_configuration(config_path)?;
    Ok(discover_registry(
        project,
        project_root,
        user_root,
        &configuration,
    ))
}
