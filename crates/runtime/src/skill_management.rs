//! Persistent custom skill sources and exact-definition management.

use crate::{
    Runtime, RuntimeError,
    project_file_write::{
        ProjectFileWriteError, atomic_replace_project_file, resolve_project_mutation_target,
    },
    skills::{
        SkillDefinitionIdentity, SkillDiagnostic, SkillMetadata, SkillRegistry, SkillScope,
        SkillSourceId, management::SkillSourceRoot,
    },
};
use hull_core::{ContentHash, ProjectId};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const CONFIG_FILE: &str = "skill-sources.json";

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillDefinitionView {
    pub identity: SkillDefinitionIdentity,
    pub source_id: SkillSourceId,
    pub name: String,
    pub description: String,
    pub status: SkillDefinitionStatus,
    pub revision: Option<ContentHash>,
    pub effective_same_name: Option<SkillDefinitionIdentity>,
    pub shadowed_by: Option<SkillSourceId>,
    /// A disabled definition would be shadowed by this source if enabled.
    pub would_shadow: Option<SkillSourceId>,
    pub would_be_active: bool,
    pub can_delete: bool,
    pub can_disable: bool,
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
            let mut configuration = read_configuration(&config_path)?;
            if configuration
                .sources
                .iter()
                .any(|source| source.scope == scope && source.canonical_root == canonical_root)
            {
                return Err(RuntimeError::SkillSourceConflict(canonical_root));
            }
            let id = SkillSourceId(format!("custom:{}", uuid::Uuid::now_v7()));
            let registered = RegisteredSource {
                id: id.clone(),
                scope: scope.clone(),
                canonical_root: canonical_root.clone(),
            };
            configuration.sources.push(registered);
            write_configuration(&config_path, &configuration)?;
            Ok(SkillSourceView {
                id,
                scope: Some(scope),
                path: Some(canonical_root),
                kind: SkillSourceKind::Custom,
                availability: SkillSourceAvailability::Available,
                can_unregister: true,
            })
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
            let mut configuration = read_configuration(&config_path)?;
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
            write_configuration(&config_path, &configuration)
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
            let mut configuration = read_configuration(&config_path)?;
            let registry = discover_registry(
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            );
            validate_definition_revision(&registry, &identity, expected_revision.as_ref())?;
            if enabled {
                configuration.disabled.retain(|item| item != &identity);
            } else if !configuration.disabled.contains(&identity) {
                configuration.disabled.push(identity);
            }
            write_configuration(&config_path, &configuration)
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
            let source_root = canonical_path
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
            validate_exact_skill_path(source_root, &canonical_path)?;
            let target = resolve_project_mutation_target(
                source_root,
                &canonical_path.to_string_lossy(),
                false,
            )
            .map_err(|_| RuntimeError::SkillDefinitionChanged(canonical_path.clone()))?;
            if target.absolute_path != canonical_path {
                return Err(RuntimeError::SkillDefinitionChanged(canonical_path));
            }
            atomic_replace_project_file::<&[u8]>(&target, expected_revision.as_ref(), None)
                .map_err(|error| match error {
                    ProjectFileWriteError::InvalidPath | ProjectFileWriteError::Conflict => {
                        RuntimeError::SkillDefinitionChanged(canonical_path.clone())
                    }
                    ProjectFileWriteError::Io => RuntimeError::SkillDefinitionIo(
                        std::io::Error::other("exact skill file deletion failed"),
                    ),
                })?;
            Ok(())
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

fn snapshot(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> SkillManagementSnapshot {
    let roots = source_roots(project, project_root, user_root, configuration);
    let registry = SkillRegistry::discover_managed(&roots, &configuration.disabled, 512);
    let discovery_complete = !registry.diagnostics().iter().any(|diagnostic| {
        diagnostic.kind == crate::skills::SkillDiagnosticKind::IncompleteDiscovery
    });
    let sources = source_views(project, configuration, &roots, registry.diagnostics());
    let definitions = registry
        .definitions()
        .iter()
        .map(|metadata| {
            definition_view(
                metadata,
                &registry,
                &configuration.disabled,
                &roots,
                discovery_complete,
            )
        })
        .collect();
    SkillManagementSnapshot {
        sources,
        definitions,
        diagnostics: registry.diagnostics().to_vec(),
        discovery_complete,
    }
}

fn definition_view(
    metadata: &SkillMetadata,
    registry: &SkillRegistry,
    disabled_identities: &[SkillDefinitionIdentity],
    roots: &[SkillSourceRoot],
    discovery_complete: bool,
) -> SkillDefinitionView {
    let identity = metadata.identity();
    let disabled = disabled_identities.contains(&identity);
    let effective = registry
        .entries()
        .iter()
        .find(|candidate| candidate.name == metadata.name);
    let status = if disabled {
        SkillDefinitionStatus::Disabled
    } else if !discovery_complete {
        SkillDefinitionStatus::Indeterminate
    } else if effective.is_some_and(|candidate| candidate.identity() == identity) {
        SkillDefinitionStatus::Active
    } else {
        SkillDefinitionStatus::Shadowed
    };
    let effective_identity = if discovery_complete {
        effective.map(SkillMetadata::identity)
    } else {
        None
    };
    let shadowed_by = (status == SkillDefinitionStatus::Shadowed)
        .then(|| effective.map(|candidate| candidate.source_id.clone()))
        .flatten();
    let would_shadow = if status == SkillDefinitionStatus::Disabled && discovery_complete {
        effective
            .filter(|candidate| {
                source_priority(&candidate.source_id, roots)
                    < source_priority(&metadata.source_id, roots)
            })
            .map(|candidate| candidate.source_id.clone())
    } else {
        None
    };
    let would_be_active =
        status == SkillDefinitionStatus::Disabled && discovery_complete && would_shadow.is_none();
    SkillDefinitionView {
        identity,
        source_id: metadata.source_id.clone(),
        name: metadata.name.clone(),
        description: metadata.description.clone(),
        status,
        revision: metadata.definition_hash.clone(),
        effective_same_name: effective_identity,
        shadowed_by,
        would_shadow,
        would_be_active,
        can_delete: metadata.scope != SkillScope::BuiltIn,
        can_disable: true,
    }
}

fn source_priority(source_id: &SkillSourceId, roots: &[SkillSourceRoot]) -> usize {
    roots
        .iter()
        .position(|root| &root.id == source_id)
        .unwrap_or(roots.len())
}

fn source_views(
    project: Option<ProjectId>,
    configuration: &SkillConfiguration,
    roots: &[SkillSourceRoot],
    diagnostics: &[SkillDiagnostic],
) -> Vec<SkillSourceView> {
    let mut views = Vec::new();
    for root in roots {
        let source = configuration
            .sources
            .iter()
            .find(|source| source.id == root.id);
        let fixed = source.is_none();
        let path = &root.path;
        let incomplete = diagnostics.iter().any(|diagnostic| {
            diagnostic.source == *path
                && diagnostic.kind == crate::skills::SkillDiagnosticKind::IncompleteDiscovery
        });
        let availability = if !path.is_dir() {
            if fixed {
                SkillSourceAvailability::Missing
            } else {
                SkillSourceAvailability::Unavailable
            }
        } else if incomplete {
            SkillSourceAvailability::Incomplete
        } else {
            SkillSourceAvailability::Available
        };
        views.push(SkillSourceView {
            id: root.id.clone(),
            scope: if root.scope == SkillScope::Project {
                project.map(SkillSourceScope::Project)
            } else {
                Some(SkillSourceScope::User)
            },
            path: Some(path.clone()),
            kind: if fixed {
                SkillSourceKind::Fixed
            } else {
                SkillSourceKind::Custom
            },
            availability,
            can_unregister: !fixed,
        });
    }
    views.push(SkillSourceView {
        id: SkillSourceId("builtin".to_owned()),
        scope: None,
        path: None,
        kind: SkillSourceKind::BuiltIn,
        availability: SkillSourceAvailability::Available,
        can_unregister: false,
    });
    views
}

fn source_roots(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> Vec<SkillSourceRoot> {
    let mut roots = Vec::new();
    if let (Some(project), Some(project_root)) = (project, project_root) {
        append_fixed_roots(&mut roots, SkillScope::Project, project_root, Some(project));
    }
    roots.extend(
        configuration
            .sources
            .iter()
            .filter_map(|source| {
                let in_scope = match source.scope {
                    SkillSourceScope::User => true,
                    SkillSourceScope::Project(project_id) => Some(project_id) == project,
                };
                if !in_scope {
                    return None;
                }
                let project_root = match source.scope {
                    SkillSourceScope::Project(_) => project_root.map(Path::to_path_buf),
                    SkillSourceScope::User => None,
                };
                Some(SkillSourceRoot {
                    id: source.id.clone(),
                    scope: if matches!(source.scope, SkillSourceScope::Project(_)) {
                        SkillScope::Project
                    } else {
                        SkillScope::User
                    },
                    path: source.canonical_root.clone(),
                    project_root,
                    fixed_project_root: false,
                    registered_custom: true,
                })
            })
            .filter(|root| root.scope == SkillScope::Project),
    );
    if let Some(user_root) = user_root {
        let canonical_user_root =
            fs::canonicalize(user_root).unwrap_or_else(|_| user_root.to_path_buf());
        append_fixed_roots(&mut roots, SkillScope::User, &canonical_user_root, None);
    }
    roots.extend(configuration.sources.iter().filter_map(|source| {
        if source.scope != SkillSourceScope::User {
            return None;
        }
        Some(SkillSourceRoot {
            id: source.id.clone(),
            scope: SkillScope::User,
            path: source.canonical_root.clone(),
            project_root: None,
            fixed_project_root: false,
            registered_custom: true,
        })
    }));
    roots
}

fn append_fixed_roots(
    roots: &mut Vec<SkillSourceRoot>,
    scope: SkillScope,
    parent: &Path,
    project: Option<ProjectId>,
) {
    for (label, relative) in [("agents", ".agents/skills"), ("claude", ".claude/skills")] {
        roots.push(SkillSourceRoot {
            id: SkillSourceId(match project {
                Some(project) => format!("fixed:project:{project}:{label}"),
                None => format!("fixed:user:{label}"),
            }),
            scope,
            path: parent.join(relative),
            project_root: (scope == SkillScope::Project).then(|| parent.to_path_buf()),
            fixed_project_root: scope == SkillScope::Project,
            registered_custom: false,
        });
    }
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

fn current_definition_revision(path: &Path) -> Result<ContentHash, RuntimeError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    Ok(ContentHash::sha256(&bytes))
}

fn identity_path(identity: &SkillDefinitionIdentity) -> PathBuf {
    match identity {
        SkillDefinitionIdentity::File { canonical_path, .. } => canonical_path.clone(),
        SkillDefinitionIdentity::BuiltIn { key } => PathBuf::from(format!("hull:skill/{key}")),
    }
}

fn validate_exact_skill_path(root: &Path, path: &Path) -> Result<(), RuntimeError> {
    if path.file_name().is_none_or(|name| name != "SKILL.md")
        || path.parent().and_then(Path::parent) != Some(root)
        || reject_symlink_components(path).is_err()
    {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    let canonical_path = fs::canonicalize(path)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if canonical_root != root
        || canonical_path != path
        || !fs::metadata(path).is_ok_and(|m| m.is_file())
    {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    Ok(())
}

fn validate_selected_root(path: &Path) -> Result<PathBuf, RuntimeError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| RuntimeError::SkillSourceUnavailable)?
            .join(path)
    };
    let canonical =
        fs::canonicalize(&absolute).map_err(|_| RuntimeError::SkillSourceUnavailable)?;
    if canonical != absolute || !fs::metadata(&canonical).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(RuntimeError::SkillSourceUnavailable);
    }
    Ok(canonical)
}

fn reject_symlink_components(path: &Path) -> Result<(), std::io::Error> {
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => current.push("/"),
            Component::Normal(part) => {
                current.push(part);
                if fs::symlink_metadata(&current)?.file_type().is_symlink() {
                    return Err(std::io::Error::other("symlink component"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => {
                return Err(std::io::Error::other("non-canonical path"));
            }
        }
    }
    Ok(())
}

pub(crate) fn configuration_path(artifact_root: &Path) -> PathBuf {
    artifact_root
        .parent()
        .unwrap_or(artifact_root)
        .join(CONFIG_FILE)
}

fn read_configuration(path: &Path) -> Result<SkillConfiguration, RuntimeError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SkillConfiguration::default())
        }
        Err(error) => Err(RuntimeError::SkillConfigurationIo(error)),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(RuntimeError::SkillConfigurationInvalid)
        }
        Ok(_) => {
            let bytes = fs::read(path).map_err(RuntimeError::SkillConfigurationIo)?;
            serde_json::from_slice(&bytes).map_err(|_| RuntimeError::SkillConfigurationInvalid)
        }
    }
}

fn write_configuration(
    path: &Path,
    configuration: &SkillConfiguration,
) -> Result<(), RuntimeError> {
    let parent = path
        .parent()
        .ok_or(RuntimeError::SkillConfigurationInvalid)?;
    fs::create_dir_all(parent).map_err(RuntimeError::SkillConfigurationIo)?;
    let bytes = serde_json::to_vec_pretty(configuration)
        .map_err(|_| RuntimeError::SkillConfigurationInvalid)?;
    let temporary = parent.join(format!(".skills-{}.tmp", uuid::Uuid::now_v7()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(RuntimeError::SkillConfigurationIo)?;
        file.write_all(&bytes)
            .map_err(RuntimeError::SkillConfigurationIo)?;
        file.sync_all()
            .map_err(RuntimeError::SkillConfigurationIo)?;
        if fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        fs::rename(&temporary, path).map_err(RuntimeError::SkillConfigurationIo)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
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

fn discover_registry(
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> SkillRegistry {
    SkillRegistry::discover_managed(
        &source_roots(project, project_root, user_root, configuration),
        &configuration.disabled,
        512,
    )
}
