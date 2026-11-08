use hull_core::{
    CommandId, ContentHash, MissionId, PodId, ProjectId, ProjectRelativePath, SeatId, SliceId,
    SourceRevision,
};
use hull_store::{
    ImportProjectDefinition, ImportProjectDefinitionMission, ImportProjectDefinitionPod,
    ImportProjectDefinitionSeat, ImportProjectDefinitionSlice, PortableDefinitionEntity,
    PortableProjectDefinitionSources, ProjectDefinitionImportOutcome,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use thiserror::Error;

use crate::{Runtime, RuntimeError};

const MANIFEST_PATH: &str = ".hull/project.json";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_REFERENCE_BYTES: usize = crate::MAX_PROJECT_FILE_BYTES;
const MAX_TOTAL_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DEFINITION_ROWS: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ValidatedProjectDefinition {
    pub root: PathBuf,
    pub source_hash: ContentHash,
    pub manifest_hash: ContentHash,
    pub manifest: ProjectDefinitionManifest,
    pub references: BTreeMap<ProjectRelativePath, HashedReference>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HashedReference {
    pub hash: ContentHash,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionManifest {
    pub version: u32,
    pub project: ProjectDefinitionProject,
    pub project_lead_seat_id: SeatId,
    pub seats: Vec<ProjectDefinitionSeat>,
    #[serde(default)]
    pub pods: Vec<ProjectDefinitionPod>,
    #[serde(default)]
    pub missions: Vec<ProjectDefinitionMission>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionProject {
    pub id: ProjectId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionSeat {
    pub id: SeatId,
    pub name: String,
    pub role: String,
    pub instructions: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionPod {
    pub id: PodId,
    pub name: String,
    #[serde(default)]
    pub members: Vec<SeatId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionMission {
    pub id: MissionId,
    pub name: String,
    pub spec: Option<String>,
    #[serde(default)]
    pub slices: Vec<ProjectDefinitionSlice>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDefinitionSlice {
    pub id: SliceId,
    pub name: String,
    pub spec: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectDefinitionError {
    #[error("this folder has no supported project definition")]
    NoDefinition,
    #[error("project definition is missing or cannot be read")]
    Read,
    #[error("project definition is larger than the supported limit")]
    TooLarge,
    #[error("project definition is invalid or unsupported")]
    Invalid,
    #[error("a referenced instruction or spec file is missing, unsafe, or too large")]
    InvalidReference,
    #[error("project definition references too much source content")]
    SourceTooLarge,
    #[error("a referenced instruction or spec changed after import")]
    SourceChanged,
    #[error("the selected folder path is unsupported by the local project store")]
    InvalidRoot,
}

#[derive(Debug, Error)]
pub enum ProjectFolderImportError {
    #[error(transparent)]
    Definition(#[from] ProjectDefinitionError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl ProjectFolderImportError {
    #[must_use]
    pub fn is_conflict(&self) -> bool {
        matches!(
            self,
            Self::Runtime(RuntimeError::Store(
                hull_store::StoreError::ProjectDefinitionConflict
            ))
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectFolderImport {
    pub project: ProjectId,
    pub name: String,
    pub created: bool,
}

/// Reads and validates one portable project definition without opening Runtime host context.
///
/// The root is canonicalized once, then every file is opened relative to a pinned directory
/// handle with no-follow semantics. Digests are computed from the bytes returned by those reads.
/// This function never initializes MCP servers, hooks, providers, schedulers, or work.
pub(crate) fn discover_project_definition(
    selected_root: &Path,
) -> Result<ValidatedProjectDefinition, ProjectDefinitionError> {
    let (root, root_handle) = open_project_root(selected_root)?;
    if root.to_str().is_none() {
        return Err(ProjectDefinitionError::InvalidRoot);
    }
    let manifest_path = ProjectRelativePath::new(MANIFEST_PATH.to_owned())
        .map_err(|_| ProjectDefinitionError::Invalid)?;
    let manifest_bytes = safe_read_relative(&root_handle, &manifest_path, MAX_MANIFEST_BYTES)?;
    let manifest: ProjectDefinitionManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|_| ProjectDefinitionError::Invalid)?;
    validate_manifest(&manifest)?;

    let mut references = BTreeMap::new();
    let mut source_bytes = manifest_bytes.len();
    for relative in manifest_references(&manifest)? {
        if relative.as_str() == MANIFEST_PATH {
            return Err(ProjectDefinitionError::InvalidReference);
        }
        if references.contains_key(&relative) {
            continue;
        }
        let remaining = MAX_TOTAL_SOURCE_BYTES
            .checked_sub(source_bytes)
            .ok_or(ProjectDefinitionError::SourceTooLarge)?;
        let bytes =
            safe_read_relative(&root_handle, &relative, MAX_REFERENCE_BYTES.min(remaining))?;
        source_bytes = source_bytes
            .checked_add(bytes.len())
            .ok_or(ProjectDefinitionError::SourceTooLarge)?;
        std::str::from_utf8(&bytes).map_err(|_| ProjectDefinitionError::InvalidReference)?;
        let hash = ContentHash::sha256(&bytes);
        references.insert(relative, HashedReference { hash, bytes });
    }

    let total = source_bytes;
    if total > MAX_TOTAL_SOURCE_BYTES {
        return Err(ProjectDefinitionError::SourceTooLarge);
    }

    let mut canonical_source = Vec::with_capacity(total.saturating_add(32));
    canonical_source.extend_from_slice(b"hull-project-definition-v1\0");
    append_sized(
        &mut canonical_source,
        MANIFEST_PATH.as_bytes(),
        &manifest_bytes,
    )?;
    for (path, file) in &references {
        append_sized(&mut canonical_source, path.as_str().as_bytes(), &file.bytes)?;
    }

    Ok(ValidatedProjectDefinition {
        root,
        source_hash: ContentHash::sha256(&canonical_source),
        manifest_hash: ContentHash::sha256(&manifest_bytes),
        manifest,
        references,
    })
}

fn discover_project_manifest(
    selected_root: &Path,
) -> Result<(ContentHash, ProjectDefinitionManifest), ProjectDefinitionError> {
    let (_, root_handle) = open_project_root(selected_root)?;
    let manifest_path = ProjectRelativePath::new(MANIFEST_PATH.to_owned())
        .map_err(|_| ProjectDefinitionError::Invalid)?;
    let manifest_bytes = safe_read_relative(&root_handle, &manifest_path, MAX_MANIFEST_BYTES)?;
    let manifest: ProjectDefinitionManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|_| ProjectDefinitionError::Invalid)?;
    validate_manifest(&manifest)?;
    Ok((ContentHash::sha256(&manifest_bytes), manifest))
}

impl Runtime {
    /// Imports a complete portable project definition without opening host integrations.
    ///
    /// Returns `Ok(None)` only when `.hull/project.json` is absent, allowing callers to retain
    /// ordinary folder-as-project behavior. Every present definition is validated before Store
    /// receives a write; Store applies the whole graph atomically or reports an unchanged no-op.
    ///
    /// # Errors
    ///
    /// Returns an error when manifest or referenced files are invalid, exceed size limits, escape
    /// the selected root, change while being read, or conflict with existing local project data.
    pub async fn import_project_folder(
        &self,
        selected_root: PathBuf,
    ) -> Result<Option<ProjectFolderImport>, ProjectFolderImportError> {
        let _operation = self.begin_public_operation()?;
        let validated =
            match tokio::task::spawn_blocking(move || discover_project_definition(&selected_root))
                .await
                .map_err(RuntimeError::StoreWorkerFailedCause)?
            {
                Ok(validated) => validated,
                Err(ProjectDefinitionError::NoDefinition) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
        let input = store_import_input(validated)?;
        let project = input.project;
        let name = input.name.clone();
        let outcome = self
            .store_call(move |store| store.import_project_definition(input))
            .await?;
        Ok(Some(ProjectFolderImport {
            project,
            name,
            created: matches!(outcome, ProjectDefinitionImportOutcome::Created(_)),
        }))
    }

    pub(super) async fn portable_seat_instructions(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<(SourceRevision, String)>, RuntimeError> {
        let authored_source = self
            .store_call(move |store| store.portable_seat_instruction_source(project, seat))
            .await?;
        if let Some(source) = authored_source {
            let roster = self.project_roster(project, 1).await?;
            let Some(root) = roster.project.root else {
                return Err(RuntimeError::ContextSourceUnavailable);
            };
            let read_path = source.path.clone();
            let expected_hash = source.content_hash.clone();
            let text = tokio::task::spawn_blocking(move || {
                read_pinned_source(&root, &read_path, &expected_hash)
            })
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)?
            .map_err(|_| RuntimeError::ContextSourceUnavailable)?;
            return Ok(Some((source, text)));
        }

        let sources: Option<PortableProjectDefinitionSources> = self
            .store_call(move |store| store.portable_project_definition_sources(project))
            .await?;
        let Some(sources) = sources else {
            return Ok(None);
        };
        let source_references = sources.references;
        let Some(source) = source_references
            .iter()
            .find(|reference| reference.entity == PortableDefinitionEntity::Seat(seat))
            .map(|reference| reference.source.clone())
        else {
            let expected_manifest_hash = sources.manifest_hash;
            let roster = self.project_roster(project, 500).await?;
            if roster.has_more {
                return Err(RuntimeError::ContextSourceUnavailable);
            }
            let Some(root) = roster.project.root else {
                return Err(RuntimeError::ContextSourceUnavailable);
            };
            let (manifest_hash, manifest) = tokio::task::spawn_blocking(move || {
                let (manifest_hash, manifest) = discover_project_manifest(&root)
                    .map_err(|_| RuntimeError::ContextSourceUnavailable)?;
                Ok::<_, RuntimeError>((manifest_hash, manifest))
            })
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)??;
            if manifest.project.id != project {
                return Err(RuntimeError::ContextSourceUnavailable);
            }
            if let Some(expected_manifest_hash) = expected_manifest_hash {
                if manifest_hash != expected_manifest_hash {
                    return Err(RuntimeError::ContextSourceUnavailable);
                }
            } else {
                let references_match =
                    manifest_references_match_sources(&manifest, &source_references)
                        .map_err(|_| RuntimeError::ContextSourceUnavailable)?;
                if !references_match
                    || roster.project.created_at.is_none_or(|created_at| {
                        roster
                            .seats
                            .iter()
                            .filter(|record| record.created_at == created_at)
                            .any(|record| !manifest.seats.iter().any(|entry| entry.id == record.id))
                    })
                {
                    return Err(RuntimeError::ContextSourceUnavailable);
                }
            }
            return if manifest.seats.iter().any(|entry| entry.id == seat) {
                Err(RuntimeError::ContextSourceUnavailable)
            } else {
                Ok(None)
            };
        };
        let roster = self.project_roster(project, 1).await?;
        let Some(root) = roster.project.root else {
            return Err(RuntimeError::ContextSourceUnavailable);
        };
        let read_root = root;
        let read_path = source.path.clone();
        let expected_hash = source.content_hash.clone();
        let text = tokio::task::spawn_blocking(move || {
            read_pinned_source(&read_root, &read_path, &expected_hash)
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)?
        .map_err(|_| RuntimeError::ContextSourceUnavailable)?;
        Ok(Some((source, text)))
    }
}

fn manifest_references_match_sources(
    manifest: &ProjectDefinitionManifest,
    sources: &[hull_store::PortableSourceReference],
) -> Result<bool, ProjectDefinitionError> {
    let mut expected = Vec::new();
    for seat in &manifest.seats {
        expected.push((
            "seat",
            seat.id.to_string(),
            checked_reference(&seat.instructions)?,
        ));
    }
    for mission in &manifest.missions {
        if let Some(path) = &mission.spec {
            expected.push(("mission", mission.id.to_string(), checked_reference(path)?));
        }
        for slice in &mission.slices {
            if let Some(path) = &slice.spec {
                expected.push(("slice", slice.id.to_string(), checked_reference(path)?));
            }
        }
    }
    let mut actual = sources
        .iter()
        .map(|reference| {
            let (kind, id) = match reference.entity {
                PortableDefinitionEntity::Seat(id) => ("seat", id.to_string()),
                PortableDefinitionEntity::Mission(id) => ("mission", id.to_string()),
                PortableDefinitionEntity::Slice(id) => ("slice", id.to_string()),
            };
            (kind, id, reference.source.path.clone())
        })
        .collect::<Vec<_>>();
    expected.sort();
    actual.sort();
    Ok(expected == actual)
}

fn store_import_input(
    validated: ValidatedProjectDefinition,
) -> Result<ImportProjectDefinition, ProjectDefinitionError> {
    let ValidatedProjectDefinition {
        root,
        source_hash,
        manifest_hash,
        manifest,
        references,
    } = validated;
    let seats = manifest
        .seats
        .into_iter()
        .map(|seat| {
            Ok(ImportProjectDefinitionSeat {
                id: seat.id,
                name: seat.name,
                role: seat.role,
                instructions: source_revision(&references, &seat.instructions)?,
            })
        })
        .collect::<Result<Vec<_>, ProjectDefinitionError>>()?;
    let pods = manifest
        .pods
        .into_iter()
        .map(|pod| ImportProjectDefinitionPod {
            id: pod.id,
            name: pod.name,
            members: pod.members,
        })
        .collect();
    let missions = manifest
        .missions
        .into_iter()
        .map(|mission| {
            let slices = mission
                .slices
                .into_iter()
                .map(|slice| {
                    Ok(ImportProjectDefinitionSlice {
                        id: slice.id,
                        name: slice.name,
                        spec: slice
                            .spec
                            .as_deref()
                            .map(|path| source_revision(&references, path))
                            .transpose()?,
                    })
                })
                .collect::<Result<Vec<_>, ProjectDefinitionError>>()?;
            Ok(ImportProjectDefinitionMission {
                id: mission.id,
                name: mission.name,
                spec: mission
                    .spec
                    .as_deref()
                    .map(|path| source_revision(&references, path))
                    .transpose()?,
                slices,
            })
        })
        .collect::<Result<Vec<_>, ProjectDefinitionError>>()?;
    Ok(ImportProjectDefinition {
        command_id: CommandId::new(),
        project: manifest.project.id,
        name: manifest.project.name,
        root,
        source_hash,
        manifest_hash,
        project_lead_seat_id: manifest.project_lead_seat_id,
        seats,
        pods,
        missions,
    })
}

fn source_revision(
    references: &BTreeMap<ProjectRelativePath, HashedReference>,
    raw_path: &str,
) -> Result<SourceRevision, ProjectDefinitionError> {
    let path = checked_reference(raw_path)?;
    let source = references
        .get(&path)
        .ok_or(ProjectDefinitionError::InvalidReference)?;
    Ok(SourceRevision::new(path, source.hash.clone()))
}

/// Reads one persisted source reference without following symlinks and verifies its pinned bytes.
pub(crate) fn read_pinned_source(
    root: &Path,
    relative: &ProjectRelativePath,
    expected_hash: &ContentHash,
) -> Result<String, ProjectDefinitionError> {
    let (_, root_handle) = open_project_root(root)?;
    let bytes = safe_read_relative(&root_handle, relative, MAX_REFERENCE_BYTES)?;
    if ContentHash::sha256(&bytes) != *expected_hash {
        return Err(ProjectDefinitionError::SourceChanged);
    }
    String::from_utf8(bytes).map_err(|_| ProjectDefinitionError::InvalidReference)
}

fn validate_manifest(manifest: &ProjectDefinitionManifest) -> Result<(), ProjectDefinitionError> {
    if manifest.version != 1
        || !valid_label(&manifest.project.name)
        || manifest.seats.is_empty()
        || manifest.seats.len() > MAX_DEFINITION_ROWS
        || manifest.pods.len() > MAX_DEFINITION_ROWS
        || manifest.missions.len() > MAX_DEFINITION_ROWS
    {
        return Err(ProjectDefinitionError::Invalid);
    }

    let mut seats = HashSet::new();
    for seat in &manifest.seats {
        validate_label(&seat.name)?;
        if !valid_label(&seat.role) || !seats.insert(seat.id) {
            return Err(ProjectDefinitionError::Invalid);
        }
        checked_reference(&seat.instructions)?;
    }
    if !seats.contains(&manifest.project_lead_seat_id) {
        return Err(ProjectDefinitionError::Invalid);
    }

    let mut pods = HashSet::new();
    let mut pod_names = HashSet::new();
    let mut assigned = HashSet::new();
    for pod in &manifest.pods {
        validate_label(&pod.name)?;
        if !pods.insert(pod.id)
            || !pod_names.insert(pod.name.as_str())
            || pod.members.len() > MAX_DEFINITION_ROWS
        {
            return Err(ProjectDefinitionError::Invalid);
        }
        let mut local_members = HashSet::new();
        for member in &pod.members {
            if !seats.contains(member)
                || !local_members.insert(*member)
                || !assigned.insert(*member)
            {
                return Err(ProjectDefinitionError::Invalid);
            }
        }
    }

    let mut missions = HashSet::new();
    let mut slices = HashSet::new();
    let mut slice_count = 0_usize;
    for mission in &manifest.missions {
        validate_label(&mission.name)?;
        if !missions.insert(mission.id) {
            return Err(ProjectDefinitionError::Invalid);
        }
        if let Some(spec) = &mission.spec {
            checked_reference(spec)?;
        }
        slice_count = slice_count
            .checked_add(mission.slices.len())
            .ok_or(ProjectDefinitionError::Invalid)?;
        if slice_count > MAX_DEFINITION_ROWS {
            return Err(ProjectDefinitionError::Invalid);
        }
        for slice in &mission.slices {
            validate_label(&slice.name)?;
            if !slices.insert(slice.id) {
                return Err(ProjectDefinitionError::Invalid);
            }
            if let Some(spec) = &slice.spec {
                checked_reference(spec)?;
            }
        }
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<(), ProjectDefinitionError> {
    if valid_label(label) {
        Ok(())
    } else {
        Err(ProjectDefinitionError::Invalid)
    }
}

fn valid_label(label: &str) -> bool {
    let trimmed = label.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 128 && !trimmed.chars().any(char::is_control)
}

fn checked_reference(value: &str) -> Result<ProjectRelativePath, ProjectDefinitionError> {
    ProjectRelativePath::new(value.to_owned()).map_err(|_| ProjectDefinitionError::Invalid)
}

fn manifest_references(
    manifest: &ProjectDefinitionManifest,
) -> Result<Vec<ProjectRelativePath>, ProjectDefinitionError> {
    let mut references = Vec::new();
    for seat in &manifest.seats {
        references.push(checked_reference(&seat.instructions)?);
    }
    for mission in &manifest.missions {
        if let Some(spec) = &mission.spec {
            references.push(checked_reference(spec)?);
        }
        for slice in &mission.slices {
            if let Some(spec) = &slice.spec {
                references.push(checked_reference(spec)?);
            }
        }
    }
    Ok(references)
}

fn append_sized(
    destination: &mut Vec<u8>,
    path: &[u8],
    content: &[u8],
) -> Result<(), ProjectDefinitionError> {
    let path_len = u64::try_from(path.len()).map_err(|_| ProjectDefinitionError::SourceTooLarge)?;
    let content_len =
        u64::try_from(content.len()).map_err(|_| ProjectDefinitionError::SourceTooLarge)?;
    destination.extend_from_slice(&path_len.to_be_bytes());
    destination.extend_from_slice(path);
    destination.extend_from_slice(&content_len.to_be_bytes());
    destination.extend_from_slice(content);
    Ok(())
}

#[cfg(unix)]
fn open_project_root(
    selected_root: &Path,
) -> Result<(PathBuf, std::fs::File), ProjectDefinitionError> {
    use std::ffi::CString;
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;

    let selected = CString::new(selected_root.as_os_str().as_encoded_bytes())
        .map_err(|_| ProjectDefinitionError::Read)?;
    // SAFETY: selected is NUL terminated and open returns a descriptor owned below on success.
    let fd = unsafe {
        libc::open(
            selected.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY,
        )
    };
    if fd < 0 {
        return Err(ProjectDefinitionError::Read);
    }
    // SAFETY: successful open returns a fresh descriptor now owned by File.
    let handle = unsafe { std::fs::File::from_raw_fd(fd) };
    let root = std::fs::canonicalize(selected_root).map_err(|_| ProjectDefinitionError::Read)?;
    let opened = handle
        .metadata()
        .map_err(|_| ProjectDefinitionError::Read)?;
    let named = std::fs::metadata(&root).map_err(|_| ProjectDefinitionError::Read)?;
    if !opened.is_dir()
        || !named.is_dir()
        || opened.dev() != named.dev()
        || opened.ino() != named.ino()
    {
        return Err(ProjectDefinitionError::Read);
    }
    Ok((root, handle))
}

#[cfg(not(unix))]
fn open_project_root(
    _selected_root: &Path,
) -> Result<(PathBuf, std::fs::File), ProjectDefinitionError> {
    Err(ProjectDefinitionError::InvalidReference)
}

#[cfg(unix)]
fn safe_read_relative(
    root: &std::fs::File,
    relative: &ProjectRelativePath,
    max_bytes: usize,
) -> Result<Vec<u8>, ProjectDefinitionError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};

    let mut parent = root.try_clone().map_err(|_| ProjectDefinitionError::Read)?;
    let components = relative.as_str().split('/').collect::<Vec<_>>();
    for component in &components[..components.len().saturating_sub(1)] {
        let name =
            CString::new(*component).map_err(|_| ProjectDefinitionError::InvalidReference)?;
        // SAFETY: parent is live, name is NUL terminated, and the returned descriptor is checked.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(open_failure(relative));
        }
        // SAFETY: successful openat returns a fresh descriptor now owned by File.
        parent = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    let leaf = CString::new(
        *components
            .last()
            .ok_or(ProjectDefinitionError::InvalidReference)?,
    )
    .map_err(|_| ProjectDefinitionError::InvalidReference)?;
    // SAFETY: parent is live, leaf is NUL terminated, and the returned descriptor is checked.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(open_failure(relative));
    }
    // SAFETY: successful openat returns a fresh descriptor now owned by File.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if !file
        .metadata()
        .map_err(|_| ProjectDefinitionError::InvalidReference)?
        .is_file()
    {
        return Err(ProjectDefinitionError::InvalidReference);
    }
    let mut bytes = Vec::new();
    file.take(
        u64::try_from(max_bytes)
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    )
    .read_to_end(&mut bytes)
    .map_err(|_| ProjectDefinitionError::InvalidReference)?;
    if bytes.len() > max_bytes {
        return Err(ProjectDefinitionError::TooLarge);
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_failure(relative: &ProjectRelativePath) -> ProjectDefinitionError {
    let error = std::io::Error::last_os_error();
    if relative.as_str() == MANIFEST_PATH && error.kind() == std::io::ErrorKind::NotFound {
        ProjectDefinitionError::NoDefinition
    } else {
        ProjectDefinitionError::InvalidReference
    }
}

#[cfg(not(unix))]
fn safe_read_relative(
    _root: &std::fs::File,
    _relative: &ProjectRelativePath,
    _max_bytes: usize,
) -> Result<Vec<u8>, ProjectDefinitionError> {
    Err(ProjectDefinitionError::InvalidReference)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ProjectId, SeatId};

    fn write_definition(root: &Path, lead: SeatId, instructions: &str) {
        std::fs::create_dir_all(root.join(".hull")).unwrap();
        std::fs::create_dir_all(root.join("roles")).unwrap();
        std::fs::write(root.join("roles/builder.md"), instructions).unwrap();
        let json = format!(
            r#"{{"version":1,"project":{{"id":"{}","name":"Example"}},"project_lead_seat_id":"{}","seats":[{{"id":"{}","name":"Builder","role":"builder","instructions":"roles/builder.md"}}],"pods":[],"missions":[]}}"#,
            ProjectId::new(),
            lead,
            lead
        );
        std::fs::write(root.join(MANIFEST_PATH), json).unwrap();
    }

    #[test]
    fn project_definition_hashes_exact_manifest_and_reference_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let lead = SeatId::new();
        write_definition(temp.path(), lead, "Build carefully\n");
        let first = discover_project_definition(temp.path()).unwrap();
        std::fs::write(temp.path().join("roles/builder.md"), "Build carefully\r\n").unwrap();
        let second = discover_project_definition(temp.path()).unwrap();
        assert_ne!(first.source_hash, second.source_hash);
        assert_ne!(
            first.references.values().next().unwrap().hash,
            second.references.values().next().unwrap().hash
        );
    }

    #[test]
    fn project_definition_absence_is_distinct_from_malformed_definition() {
        let temp = tempfile::tempdir().unwrap();

        assert!(matches!(
            discover_project_definition(temp.path()),
            Err(ProjectDefinitionError::NoDefinition)
        ));
    }

    #[test]
    fn project_definition_rejects_missing_or_unknown_lead_before_import() {
        let temp = tempfile::tempdir().unwrap();
        let lead = SeatId::new();
        write_definition(temp.path(), lead, "Instructions");
        let path = temp.path().join(MANIFEST_PATH);
        let mut manifest = std::fs::read_to_string(&path).unwrap();
        let lead_field = format!("\"project_lead_seat_id\":\"{lead}\"");
        let unknown_lead = format!("\"project_lead_seat_id\":\"{}\"", SeatId::new());
        manifest = manifest.replace(&lead_field, &unknown_lead);
        std::fs::write(path, manifest).unwrap();
        assert!(matches!(
            discover_project_definition(temp.path()),
            Err(ProjectDefinitionError::Invalid)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn project_definition_rejects_symlinked_reference_escaping_root() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let lead = SeatId::new();
        write_definition(temp.path(), lead, "placeholder");
        std::fs::write(outside.path().join("outside.md"), "secret").unwrap();
        std::fs::remove_file(temp.path().join("roles/builder.md")).unwrap();
        symlink(
            outside.path().join("outside.md"),
            temp.path().join("roles/builder.md"),
        )
        .unwrap();
        assert!(matches!(
            discover_project_definition(temp.path()),
            Err(ProjectDefinitionError::InvalidReference)
        ));
    }

    #[test]
    fn project_definition_rejects_missing_instruction_source() {
        let temp = tempfile::tempdir().unwrap();
        let lead = SeatId::new();
        write_definition(temp.path(), lead, "Instructions");
        std::fs::remove_file(temp.path().join("roles/builder.md")).unwrap();

        assert!(matches!(
            discover_project_definition(temp.path()),
            Err(ProjectDefinitionError::InvalidReference)
        ));
    }

    #[test]
    fn project_definition_rejects_instruction_bytes_changed_after_import() {
        let temp = tempfile::tempdir().unwrap();
        let lead = SeatId::new();
        write_definition(temp.path(), lead, "Original instructions");
        let validated = discover_project_definition(temp.path()).unwrap();
        let (path, source) = validated.references.first_key_value().unwrap();
        std::fs::write(temp.path().join(path.as_str()), "Changed instructions").unwrap();

        assert!(matches!(
            read_pinned_source(&validated.root, path, &source.hash),
            Err(ProjectDefinitionError::SourceChanged)
        ));
    }
}
