//! Path-based target resolution with directory-anchored mutations for project files.
use crate::{Runtime, project_mutation};
use hull_core::{ContentHash, ProjectId, ToolCall, ToolOutcome};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

pub(crate) use hull_store::ProjectFileWriteError;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ProjectMutationEntryIdentity {
    pub(crate) parent_device: u64,
    pub(crate) parent_inode: u64,
    pub(crate) leaf_name_hex: String,
}

impl ProjectMutationEntryIdentity {
    pub(crate) fn new(parent_device: u64, parent_inode: u64, leaf: &[u8]) -> Self {
        Self {
            parent_device,
            parent_inode,
            leaf_name_hex: leaf.iter().map(|byte| format!("{byte:02x}")).collect(),
        }
    }

    pub(crate) fn matches(&self, parent_device: u64, parent_inode: u64, leaf: &[u8]) -> bool {
        self.parent_device == parent_device
            && self.parent_inode == parent_inode
            && self.leaf_name_hex
                == leaf
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProjectMutationTarget {
    pub(crate) absolute_path: PathBuf,
    pub(crate) display_path: String,
    pub(crate) identity: ProjectMutationEntryIdentity,
}

pub(crate) fn resolve_project_mutation_target(
    root: &Path,
    raw_path: &str,
    create_parent: bool,
) -> Result<ProjectMutationTarget, ProjectFileWriteError> {
    if raw_path.is_empty() || raw_path.as_bytes().contains(&0) {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let home = Path::new(raw_path)
        .strip_prefix("~")
        .ok()
        .zip(std::env::home_dir())
        .map(|(rest, home)| home.join(rest));
    let requested = home.as_deref().unwrap_or(Path::new(raw_path));
    let candidate = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        let root = fs::canonicalize(root).map_err(|_| ProjectFileWriteError::InvalidPath)?;
        if !root.is_dir() {
            return Err(ProjectFileWriteError::InvalidPath);
        }
        root.join(requested)
    };
    let absolute_path = resolve_target_path(&candidate, create_parent, 0)?;
    let parent = absolute_path
        .parent()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = absolute_path
        .file_name()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let metadata = fs::metadata(parent).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    if !metadata.is_dir() {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let identity =
        ProjectMutationEntryIdentity::new(metadata.dev(), metadata.ino(), leaf.as_bytes());
    Ok(ProjectMutationTarget {
        absolute_path,
        display_path: raw_path.to_owned(),
        identity,
    })
}

fn resolve_target_path(
    candidate: &Path,
    create_parent: bool,
    depth: usize,
) -> Result<PathBuf, ProjectFileWriteError> {
    if depth >= 40 {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    match fs::symlink_metadata(candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let link = fs::read_link(candidate).map_err(|_| ProjectFileWriteError::Io)?;
            let target = if link.is_absolute() {
                link
            } else {
                candidate
                    .parent()
                    .ok_or(ProjectFileWriteError::InvalidPath)?
                    .join(link)
            };
            resolve_target_path(&target, create_parent, depth + 1)
        }
        Ok(metadata) if metadata.is_file() => {
            fs::canonicalize(candidate).map_err(|_| ProjectFileWriteError::Io)
        }
        Ok(_) => Err(ProjectFileWriteError::InvalidPath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = candidate
                .parent()
                .ok_or(ProjectFileWriteError::InvalidPath)?;
            if create_parent {
                fs::create_dir_all(parent).map_err(|_| ProjectFileWriteError::Io)?;
            }
            let parent =
                fs::canonicalize(parent).map_err(|_| ProjectFileWriteError::InvalidPath)?;
            let leaf = candidate
                .file_name()
                .ok_or(ProjectFileWriteError::InvalidPath)?;
            let target = parent.join(leaf);
            match fs::symlink_metadata(&target) {
                Ok(_) => resolve_target_path(&target, create_parent, depth + 1),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
                Err(_) => Err(ProjectFileWriteError::Io),
            }
        }
        Err(_) => Err(ProjectFileWriteError::Io),
    }
}

pub(crate) fn atomic_replace_project_file<R: Read>(
    target: &ProjectMutationTarget,
    expected: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let (parent, leaf) = open_target_parent(target)?;
    hull_store::replace_in_directory(&parent, &leaf, expected, after)
}

fn open_target_parent(
    target: &ProjectMutationTarget,
) -> Result<(File, CString), ProjectFileWriteError> {
    let path = &target.absolute_path;
    let parent = path.parent().ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = path.file_name().ok_or(ProjectFileWriteError::InvalidPath)?;
    if !target.identity.matches(
        target.identity.parent_device,
        target.identity.parent_inode,
        leaf.as_bytes(),
    ) {
        return Err(ProjectFileWriteError::Conflict);
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let directory = options
        .open(parent)
        .map_err(|_| ProjectFileWriteError::Conflict)?;
    let metadata = directory
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?;
    if !target
        .identity
        .matches(metadata.dev(), metadata.ino(), leaf.as_bytes())
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    let leaf = CString::new(leaf.as_bytes()).map_err(|_| ProjectFileWriteError::InvalidPath)?;
    Ok((directory, leaf))
}

pub(crate) fn verify_target_identity(
    target: &ProjectMutationTarget,
) -> Result<(), ProjectFileWriteError> {
    let parent = target
        .absolute_path
        .parent()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let leaf = target
        .absolute_path
        .file_name()
        .ok_or(ProjectFileWriteError::InvalidPath)?;
    let metadata = fs::metadata(parent).map_err(|_| ProjectFileWriteError::Conflict)?;
    if !target
        .identity
        .matches(metadata.dev(), metadata.ino(), leaf.as_bytes())
    {
        return Err(ProjectFileWriteError::Conflict);
    }
    Ok(())
}

impl Runtime {
    pub(super) async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        run: &hull_core::RunContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Cancelled;
        }
        let Some(raw_path) = call
            .arguments()
            .get("path")
            .and_then(serde_json::Value::as_str)
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "file path must be text".into(),
            };
        };
        let raw_path = raw_path.to_owned();
        let file_contents = call.arguments()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let expected_hash = call.arguments()["expected_hash"]
            .as_str()
            .map(|value| ContentHash::new(value.to_owned()))
            .transpose();
        let Ok(expected_hash) = expected_hash else {
            return ToolOutcome::Error {
                code: "invalid_hash".into(),
                message: "expected_hash must be JSON null (not the string \"null\") to create a new file, or the 64-character hexadecimal hash from project.read_file to replace an existing one".into(),
            };
        };
        let resolve_root = root.clone();
        let resolve_path = raw_path.clone();
        let path = match tokio::task::spawn_blocking(move || {
            crate::project_file_write::resolve_project_mutation_target(
                &resolve_root,
                &resolve_path,
                true,
            )
        })
        .await
        {
            Ok(Ok(path)) => path,
            Ok(Err(_)) => {
                return ToolOutcome::Error {
                    code: "invalid_path".into(),
                    message: "file path could not be resolved".into(),
                };
            }
            Err(_) => {
                return ToolOutcome::Error {
                    code: "path_resolution_failed".into(),
                    message: "file path resolution worker failed before writing".into(),
                };
            }
        };
        let bytes = file_contents.into_bytes();
        match self
            .write_project_file(
                path,
                run.owner,
                expected_hash,
                Some(std::io::Cursor::new(bytes)),
                cancellation,
            )
            .await
        {
            Ok(Some(result)) => {
                crate::project_edit::invalidate_read(self, project, run.owner, run.run, &raw_path);
                ToolOutcome::Success {
                    content: vec![hull_core::ContentBlock::Text {
                        text: format!("installed {} {}", result.path, result.new_hash),
                    }],
                }
            }
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::Cancelled) => ToolOutcome::Cancelled,
            Err(project_mutation::ProjectMutationWriteError::Claimed(holder)) => {
                ToolOutcome::Error {
                    code: "file_claimed".into(),
                    message: self.file_claim_message(holder).await,
                }
            }
            Err(project_mutation::ProjectMutationWriteError::InvalidPath) => ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path or root is invalid".into(),
            },
            Err(project_mutation::ProjectMutationWriteError::OutcomeUnknown) => {
                ToolOutcome::Error {
                    code: "outcome_unknown".into(),
                    message: "the write may have been installed; inspect the file before retrying"
                        .into(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
