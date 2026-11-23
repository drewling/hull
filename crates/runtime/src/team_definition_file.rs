use crate::{
    ProjectFolderImport, ProjectFolderImportError, Runtime, RuntimeError, project_file_write,
    project_root::BoundProjectRoot,
};
use hull_core::{
    ContentHash, MissionId, PodId, ProjectId, ProjectRelativePath, SeatId, SeatModelRoute,
    SeatModelTarget, SliceId,
};
use hull_store::{
    ProjectTeamDefinition, ProjectTeamMission, ProjectTeamPod, ProjectTeamSeat, ProjectTeamSlice,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Cursor, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
};
use thiserror::Error;

pub(crate) const TEAM_DEFINITION_FILE_PATH: &str = ".hull/team.toml";
const TEAM_DEFINITION_VERSION: u32 = 1;
const MAX_TEAM_DEFINITION_BYTES: usize = crate::MAX_PROJECT_FILE_BYTES;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamDefinitionIssue {
    pub path: String,
    pub reason: String,
}

impl std::fmt::Display for ProjectTeamDefinitionIssue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.path, self.reason)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTeamFileStatus {
    Found(ProjectTeamDefinition),
    Missing,
    Invalid(String),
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
            ProjectTeamFileStatus::Invalid(reason) => reason.clone(),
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
                    model_route: match &seat.model {
                        SeatModelTarget::HostDefault => None,
                        SeatModelTarget::Explicit(route) => Some(route.route_id.clone()),
                    },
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
                let model = match seat.model_route {
                    Some(route_id) => SeatModelTarget::Explicit(
                        SeatModelRoute::new(route_id).map_err(|_| "seat model route is invalid")?,
                    ),
                    None => SeatModelTarget::HostDefault,
                };
                Ok(ProjectTeamSeat {
                    id: seat.id,
                    name: seat.name,
                    role: seat.role,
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
        return invalid_read("project folder changed or is unavailable", None);
    }
    let relative = match ProjectRelativePath::new(TEAM_DEFINITION_FILE_PATH.to_owned()) {
        Ok(path) => path,
        Err(_) => return invalid_read("team-definition path is invalid", None),
    };
    let (parent, leaf) = match bound.open_parent(&relative, false) {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return missing_read(),
        Err(_) => return invalid_read("file path cannot be opened safely", None),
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
            _ => invalid_read("file cannot be opened safely", None),
        };
    }
    // SAFETY: openat returned a fresh descriptor now owned by this File.
    let mut file = unsafe { File::from_raw_fd(descriptor) };
    let metadata = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return invalid_read("path is not a regular file", None),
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
        return invalid_read("file could not be read", None);
    }
    if bytes.len() > MAX_TEAM_DEFINITION_BYTES {
        return invalid_read("file exceeds the 1 MiB size limit", None);
    }
    let hash = ContentHash::sha256(&bytes);
    if bound.verify_current().is_err() {
        return invalid_read("project folder changed while reading the file", None);
    }
    let text = match std::str::from_utf8(&bytes) {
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

pub(crate) fn write_project_team_file(
    bound: &BoundProjectRoot,
    definition: &ProjectTeamDefinition,
    expected_hash: Option<&ContentHash>,
) -> Result<(), ProjectTeamFileWriteError> {
    let file = TeamDefinitionFile::from_definition(definition);
    let text = toml::to_string_pretty(&file).map_err(|_| ProjectTeamFileWriteError::Serialize)?;
    if text.len() > MAX_TEAM_DEFINITION_BYTES {
        return Err(ProjectTeamFileWriteError::TooLarge);
    }
    let current = read_project_team_file(bound);
    if matches!(current.status, ProjectTeamFileStatus::Invalid(_)) {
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
        .map_err(map_parent_open_error)?;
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
        .map_err(|_| ProjectTeamFileWriteError::Conflict)
}

fn missing_read() -> ProjectTeamFileRead {
    ProjectTeamFileRead {
        status: ProjectTeamFileStatus::Missing,
        expected_hash: None,
    }
}

fn invalid_read(reason: &str, expected_hash: Option<ContentHash>) -> ProjectTeamFileRead {
    ProjectTeamFileRead {
        status: ProjectTeamFileStatus::Invalid(reason.to_owned()),
        expected_hash,
    }
}

fn map_parent_open_error(error: std::io::Error) -> ProjectTeamFileWriteError {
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
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Runtime {
    pub(crate) async fn prepare_project_team_definition(
        &self,
        project: ProjectId,
    ) -> Result<(), RuntimeError> {
        let snapshot = self
            .store_call(move |store| store.project_team_definition(project))
            .await?;
        let root_is_pinned = self
            .inner
            .project_roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&project);
        if !root_is_pinned {
            self.pin_project_roots().await?;
        }
        let root = snapshot.root;
        let bound_root = self.bound_project_root(project).await?;
        if bound_root.path() != root.as_path() {
            return Err(RuntimeError::ProjectRootChanged);
        }
        let read_root = bound_root.clone();
        let file = tokio::task::spawn_blocking(move || {
            read_root.verify_current()?;
            let file = read_project_team_file(&read_root);
            read_root.verify_current()?;
            Ok::<_, RuntimeError>(file)
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)??;
        let issue = file.issue();
        match file.status {
            ProjectTeamFileStatus::Found(definition) if definition != snapshot.definition => {
                self.apply_project_team_definition(root, definition).await?;
            }
            ProjectTeamFileStatus::Found(_) => {}
            ProjectTeamFileStatus::Missing => {
                let expected_hash = file.expected_hash;
                let write_root = bound_root.clone();
                let definition = snapshot.definition;
                let result = tokio::task::spawn_blocking(move || {
                    write_root.verify_current()?;
                    let result =
                        write_project_team_file(&write_root, &definition, expected_hash.as_ref());
                    write_root.verify_current()?;
                    Ok::<_, RuntimeError>(result)
                })
                .await
                .map_err(RuntimeError::StoreWorkerFailedCause)??;
                if let Err(error) = result {
                    report_team_definition_issue(ProjectTeamDefinitionIssue {
                        path: TEAM_DEFINITION_FILE_PATH.to_owned(),
                        reason: error.to_string(),
                    });
                }
            }
            ProjectTeamFileStatus::Invalid(_) => {
                if let Some(issue) = issue {
                    report_team_definition_issue(issue);
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn import_project_team_definition(
        &self,
        selected_root: PathBuf,
    ) -> Result<Option<ProjectFolderImport>, ProjectFolderImportError> {
        let (root, bound, file) = tokio::task::spawn_blocking(move || {
            let root =
                fs::canonicalize(selected_root).map_err(|_| crate::ProjectDefinitionError::Read)?;
            let bound = BoundProjectRoot::open(root.clone())
                .map_err(|_| crate::ProjectDefinitionError::Read)?;
            let file = read_project_team_file(&bound);
            bound
                .verify_current()
                .map_err(|_| crate::ProjectDefinitionError::Read)?;
            Ok::<_, crate::ProjectDefinitionError>((root, bound, file))
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)??;
        let issue = file.issue();
        let definition = match file.status {
            ProjectTeamFileStatus::Found(definition) => definition,
            ProjectTeamFileStatus::Missing => return Ok(None),
            ProjectTeamFileStatus::Invalid(_) => {
                if let Some(issue) = issue {
                    report_team_definition_issue(issue);
                }
                return Ok(None);
            }
        };
        let project = definition.project;
        let name = definition.name.clone();
        let bound = std::sync::Arc::new(bound);
        let inner = self.inner.clone();
        let outcome = self
            .store_change(None, None, move |store| {
                let outcome = store.sync_project_team_definition(&root, definition)?;
                inner
                    .project_roots
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .entry(project)
                    .or_insert(Some(bound));
                Ok(outcome)
            })
            .await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(RuntimeError::Store(
                error @ (hull_store::StoreError::InvalidProjectDefinition
                | hull_store::StoreError::InvalidProjectName
                | hull_store::StoreError::InvalidSeatModelRoute
                | hull_store::StoreError::ProjectDefinitionConflict),
            )) => {
                report_team_definition_issue(ProjectTeamDefinitionIssue {
                    path: TEAM_DEFINITION_FILE_PATH.to_owned(),
                    reason: format!("definition was not applied: {error}"),
                });
                return Ok(None);
            }
            Err(error) => return Err(ProjectFolderImportError::Runtime(error)),
        };
        Ok(Some(ProjectFolderImport {
            project,
            name,
            created: matches!(
                outcome,
                hull_store::ProjectTeamDefinitionSyncOutcome::Created
            ),
        }))
    }

    async fn apply_project_team_definition(
        &self,
        root: PathBuf,
        definition: ProjectTeamDefinition,
    ) -> Result<(), RuntimeError> {
        match self
            .store_change(None, None, move |store| {
                store.sync_project_team_definition(&root, definition)
            })
            .await
        {
            Ok(_) => Ok(()),
            Err(RuntimeError::Store(
                error @ (hull_store::StoreError::InvalidProjectDefinition
                | hull_store::StoreError::InvalidProjectName
                | hull_store::StoreError::InvalidSeatModelRoute
                | hull_store::StoreError::ProjectDefinitionConflict),
            )) => {
                report_team_definition_issue(ProjectTeamDefinitionIssue {
                    path: TEAM_DEFINITION_FILE_PATH.to_owned(),
                    reason: format!("definition was not applied: {error}"),
                });
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

pub(crate) fn report_team_definition_issue(issue: ProjectTeamDefinitionIssue) {
    tracing::warn!(path = %issue.path, reason = %issue.reason, "project team definition was not applied");
}

#[cfg(test)]
mod tests;
