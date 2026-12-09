use crate::{
    ProjectFolderImport, ProjectFolderImportError, Runtime, RuntimeChange, RuntimeError,
    project_file_write, project_root::BoundProjectRoot,
};
use hull_core::{
    ContentHash, DecisionId, MissionId, PodId, ProjectId, ProjectRelativePath, SeatId,
    SeatModelRoute, SliceId,
};
use hull_store::{
    ProjectTeamDefinition, ProjectTeamMission, ProjectTeamPod, ProjectTeamSeat, ProjectTeamSlice,
    Store, StoreError,
};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
#[cfg(unix)]
use std::{
    fs::{self, File},
    io::Cursor,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};
#[cfg(windows)]
mod windows_write;
use thiserror::Error;

pub(crate) const TEAM_DEFINITION_FILE_PATH: &str = ".hull/team.toml";
const TEAM_DEFINITION_VERSION: u32 = 1;
const MAX_TEAM_DEFINITION_BYTES: usize = crate::MAX_PROJECT_FILE_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectTeamDefinitionIssueKind {
    InvalidFile,
    SyncWriteFailed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectTeamDefinitionIssue {
    pub(crate) path: String,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTeamFileStatus {
    Found(ProjectTeamDefinition),
    Missing,
    Invalid(String),
    Unavailable(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectTeamFileRead {
    pub status: ProjectTeamFileStatus,
    pub expected_hash: Option<ContentHash>,
}

impl ProjectTeamFileRead {
    pub(crate) fn issue(&self) -> Option<ProjectTeamDefinitionIssue> {
        let reason = match &self.status {
            ProjectTeamFileStatus::Found(_) => return None,
            ProjectTeamFileStatus::Missing => {
                "file is missing; using the current project graph".to_owned()
            }
            ProjectTeamFileStatus::Invalid(reason) | ProjectTeamFileStatus::Unavailable(reason) => {
                reason.clone()
            }
        };
        Some(ProjectTeamDefinitionIssue {
            path: TEAM_DEFINITION_FILE_PATH.to_owned(),
            reason,
        })
    }
}

#[derive(Debug, Error)]
pub(crate) enum ProjectTeamFileWriteError {
    #[error("the project folder or team-definition path is unsafe")]
    InvalidPath,
    #[error("the team-definition file changed while it was being saved")]
    Conflict,
    #[error("the team-definition file could not be written")]
    Io,
    #[error("the team-definition file exceeds the supported size")]
    TooLarge,
    #[error("the invalid team-definition file was preserved")]
    InvalidFile,
    #[error("the team definition could not be serialized")]
    Serialize,
}

pub(crate) struct ProjectTeamDefinitionPreparation {
    pub(crate) root: PathBuf,
    pub(crate) bound_root: Option<std::sync::Arc<BoundProjectRoot>>,
    pub(crate) definition: ProjectTeamDefinition,
    pub(crate) expected_hash: Option<ContentHash>,
    pub(crate) invalid_file: bool,
    pub(crate) file_missing: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTeamDefinitionWritePolicy {
    RollbackOnFailure,
    KeepStoreChangesOnFailure,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamDefinitionFile {
    version: u32,
    project: TeamProjectFile,
    seats: Vec<TeamSeatFile>,
    pods: Vec<TeamPodFile>,
    missions: Vec<TeamMissionFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamProjectFile {
    id: ProjectId,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_lead_seat_id: Option<SeatId>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamSeatFile {
    id: SeatId,
    name: String,
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pod_id: Option<PodId>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamPodFile {
    id: PodId,
    name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamMissionFile {
    id: MissionId,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done_condition: Option<String>,
    slices: Vec<TeamSliceFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TeamSliceFile {
    id: SliceId,
    name: String,
}

impl TeamDefinitionFile {
    fn from_definition(definition: &ProjectTeamDefinition) -> Self {
        Self {
            version: TEAM_DEFINITION_VERSION,
            project: TeamProjectFile {
                id: definition.project,
                name: definition.name.clone(),
                project_lead_seat_id: definition.project_lead_seat_id,
            },
            seats: definition
                .seats
                .iter()
                .map(|seat| TeamSeatFile {
                    id: seat.id,
                    name: seat.name.clone(),
                    role: seat.role.clone(),
                    icon: seat.icon.clone(),
                    role_prompt: seat.role_prompt.clone(),
                    model_route: seat.model.as_ref().map(|route| route.route_id.clone()),
                    pod_id: seat.pod,
                })
                .collect(),
            pods: definition
                .pods
                .iter()
                .map(|pod| TeamPodFile {
                    id: pod.id,
                    name: pod.name.clone(),
                })
                .collect(),
            missions: definition
                .missions
                .iter()
                .map(|mission| TeamMissionFile {
                    id: mission.id,
                    name: mission.name.clone(),
                    goal: mission.goal.clone(),
                    done_condition: mission.done_condition.clone(),
                    slices: mission
                        .slices
                        .iter()
                        .map(|slice| TeamSliceFile {
                            id: slice.id,
                            name: slice.name.clone(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn into_definition(self) -> Result<ProjectTeamDefinition, String> {
        if self.version != TEAM_DEFINITION_VERSION {
            return Err(format!("unsupported file version {}", self.version));
        }
        let seats = self
            .seats
            .into_iter()
            .map(|seat| {
                let model = seat
                    .model_route
                    .map(SeatModelRoute::new)
                    .transpose()
                    .map_err(|_| "seat model route is invalid")?;
                Ok(ProjectTeamSeat {
                    id: seat.id,
                    name: seat.name,
                    role: seat.role,
                    icon: seat.icon,
                    role_prompt: seat.role_prompt,
                    model,
                    pod: seat.pod_id,
                })
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let pods = self
            .pods
            .into_iter()
            .map(|pod| ProjectTeamPod {
                id: pod.id,
                name: pod.name,
            })
            .collect();
        let missions = self
            .missions
            .into_iter()
            .map(|mission| ProjectTeamMission {
                id: mission.id,
                name: mission.name,
                goal: mission.goal,
                done_condition: mission.done_condition,
                slices: mission
                    .slices
                    .into_iter()
                    .map(|slice| ProjectTeamSlice {
                        id: slice.id,
                        name: slice.name,
                    })
                    .collect(),
            })
            .collect();
        Ok(ProjectTeamDefinition {
            project: self.project.id,
            name: self.project.name,
            project_lead_seat_id: self.project.project_lead_seat_id,
            seats,
            pods,
            missions,
        })
    }
}

pub(crate) fn read_project_team_file(bound: &BoundProjectRoot) -> ProjectTeamFileRead {
    if bound.verify_current().is_err() {
        return unavailable_read("project folder changed or is unavailable");
    }
    let relative = match ProjectRelativePath::new(TEAM_DEFINITION_FILE_PATH.to_owned()) {
        Ok(path) => path,
        Err(_) => return unavailable_read("team-definition path is invalid"),
    };
    #[cfg(unix)]
    let mut file = {
        let (parent, leaf) = match bound.open_parent(&relative, false) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return missing_read(),
            Err(_) => return unavailable_read("file path cannot be opened safely"),
        };
        // SAFETY: parent is an open directory and leaf is NUL-terminated.
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return match std::io::Error::last_os_error().kind() {
                std::io::ErrorKind::NotFound => missing_read(),
                _ => unavailable_read("file cannot be opened safely"),
            };
        }
        // SAFETY: openat returned a fresh descriptor now owned by this File.
        unsafe { File::from_raw_fd(descriptor) }
    };
    #[cfg(windows)]
    let mut file =
        match crate::project_root::windows::open_relative_file(bound.directory(), &relative) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return missing_read(),
            Err(_) => return unavailable_read("file cannot be opened safely"),
        };
    let metadata = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return unavailable_read("path is not a regular file"),
    };
    if metadata.len() > MAX_TEAM_DEFINITION_BYTES as u64 {
        return invalid_read("file exceeds the 1 MiB size limit", None);
    }
    let mut bytes = Vec::new();
    if file
        .by_ref()
        .take(MAX_TEAM_DEFINITION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return unavailable_read("file could not be read");
    }
    if bytes.len() > MAX_TEAM_DEFINITION_BYTES {
        return invalid_read("file exceeds the 1 MiB size limit", None);
    }
    let hash = ContentHash::sha256(&bytes);
    if bound.verify_current().is_err() {
        return unavailable_read("project folder changed while reading the file");
    }
    parse_team_definition_file(&bytes, hash)
}

fn parse_team_definition_file(bytes: &[u8], hash: ContentHash) -> ProjectTeamFileRead {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return invalid_read("file is not valid UTF-8", Some(hash)),
    };
    let file = match toml::from_str::<TeamDefinitionFile>(text) {
        Ok(file) => file,
        Err(error) => return invalid_read(&format!("invalid TOML: {error}"), Some(hash)),
    };
    match file.into_definition() {
        Ok(definition) => ProjectTeamFileRead {
            status: ProjectTeamFileStatus::Found(definition),
            expected_hash: Some(hash),
        },
        Err(reason) => invalid_read(&reason, Some(hash)),
    }
}

#[cfg(unix)]
pub(crate) fn write_project_team_file(
    bound: &BoundProjectRoot,
    definition: &ProjectTeamDefinition,
    expected_hash: Option<&ContentHash>,
) -> Result<ContentHash, ProjectTeamFileWriteError> {
    let file = TeamDefinitionFile::from_definition(definition);
    let text = toml::to_string_pretty(&file).map_err(|_| ProjectTeamFileWriteError::Serialize)?;
    if text.len() > MAX_TEAM_DEFINITION_BYTES {
        return Err(ProjectTeamFileWriteError::TooLarge);
    }
    let content_hash = ContentHash::sha256(text.as_bytes());
    let current = read_project_team_file(bound);
    if matches!(
        current.status,
        ProjectTeamFileStatus::Invalid(_) | ProjectTeamFileStatus::Unavailable(_)
    ) {
        return Err(ProjectTeamFileWriteError::InvalidFile);
    }
    if current.expected_hash.as_ref() != expected_hash {
        return Err(ProjectTeamFileWriteError::Conflict);
    }
    bound
        .verify_current()
        .map_err(|_| ProjectTeamFileWriteError::Conflict)?;
    let relative = ProjectRelativePath::new(TEAM_DEFINITION_FILE_PATH.to_owned())
        .map_err(|_| ProjectTeamFileWriteError::InvalidPath)?;
    let (parent, leaf) = bound
        .open_parent(&relative, true)
        .map_err(|error| map_parent_open_error(&error))?;
    let metadata = parent
        .metadata()
        .map_err(|_| ProjectTeamFileWriteError::Io)?;
    let target = project_file_write::ProjectMutationTarget {
        absolute_path: PathBuf::from(bound.path()).join(relative.as_str()),
        display_path: TEAM_DEFINITION_FILE_PATH.to_owned(),
        identity: project_file_write::ProjectMutationEntryIdentity {
            parent_device: metadata.dev(),
            parent_inode: metadata.ino(),
            leaf_name_hex: hex(leaf.as_bytes()),
        },
    };
    project_file_write::atomic_replace_project_file(
        &target,
        expected_hash,
        Some(Cursor::new(text.into_bytes())),
    )
    .map_err(map_atomic_write_error)?;
    bound
        .verify_current()
        .map_err(|_| ProjectTeamFileWriteError::Conflict)?;
    Ok(content_hash)
}

#[cfg(windows)]
pub(crate) fn write_project_team_file(
    bound: &BoundProjectRoot,
    definition: &ProjectTeamDefinition,
    expected_hash: Option<&ContentHash>,
) -> Result<ContentHash, ProjectTeamFileWriteError> {
    windows_write::write(bound, definition, expected_hash)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn write_project_team_file(
    _bound: &BoundProjectRoot,
    _definition: &ProjectTeamDefinition,
    _expected_hash: Option<&ContentHash>,
) -> Result<ContentHash, ProjectTeamFileWriteError> {
    Err(ProjectTeamFileWriteError::Io)
}
fn missing_read() -> ProjectTeamFileRead {
    ProjectTeamFileRead {
        status: ProjectTeamFileStatus::Missing,
        expected_hash: None,
    }
}

fn unavailable_read(reason: &str) -> ProjectTeamFileRead {
    ProjectTeamFileRead {
        status: ProjectTeamFileStatus::Unavailable(reason.to_owned()),
        expected_hash: None,
    }
}

fn invalid_read(reason: &str, expected_hash: Option<ContentHash>) -> ProjectTeamFileRead {
    ProjectTeamFileRead {
        status: ProjectTeamFileStatus::Invalid(reason.to_owned()),
        expected_hash,
    }
}

fn map_parent_open_error(error: &std::io::Error) -> ProjectTeamFileWriteError {
    if error.kind() == std::io::ErrorKind::NotFound
        || error.kind() == std::io::ErrorKind::InvalidInput
    {
        ProjectTeamFileWriteError::InvalidPath
    } else {
        ProjectTeamFileWriteError::Io
    }
}

fn map_atomic_write_error(
    error: project_file_write::ProjectFileWriteError,
) -> ProjectTeamFileWriteError {
    match error {
        project_file_write::ProjectFileWriteError::InvalidPath => {
            ProjectTeamFileWriteError::InvalidPath
        }
        project_file_write::ProjectFileWriteError::Conflict => ProjectTeamFileWriteError::Conflict,
        project_file_write::ProjectFileWriteError::Io => ProjectTeamFileWriteError::Io,
        project_file_write::ProjectFileWriteError::UnsupportedPlatform => {
            ProjectTeamFileWriteError::Io
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

mod runtime_sync;

#[cfg(all(test, unix))]
mod tests;
