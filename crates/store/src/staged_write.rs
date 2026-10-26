use super::{
    CommandId, ContentHash, FileWriteConflictReason, FileWriteStatus, ProjectRelativePath,
    StagedWriteRecord, StoreError,
};
use rusqlite::Transaction;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub(super) fn canonical_project_root(path: &Path) -> Result<PathBuf, StoreError> {
    let root = fs::canonicalize(path)
        .map_err(|source| StoreError::caused(StoreError::InvalidStagedWritePath, source))?;
    if !root.is_dir() {
        return Err(StoreError::InvalidStagedWritePath);
    }
    Ok(root)
}

pub(super) fn stage_directory(root: &Path, create: bool) -> Result<PathBuf, StoreError> {
    let hull = root.join(".hull");
    let staging = hull.join("staging");
    for directory in [&hull, &staging] {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                match fs::create_dir(directory) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(directory)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::InvalidStagedWritePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(StoreError::Io(error));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(staging)
}

pub(super) fn stage_path(root: &Path, command_id: CommandId) -> PathBuf {
    root.join(".hull")
        .join("staging")
        .join(format!("{command_id}.stage"))
}

pub(super) fn backup_path(root: &Path, command_id: CommandId) -> PathBuf {
    root.join(".hull")
        .join("staging")
        .join(format!("{command_id}.backup"))
}

pub(super) fn checked_target_path(
    root: &Path,
    relative: &ProjectRelativePath,
    create_parent: bool,
) -> Result<PathBuf, StoreError> {
    let mut current = root.to_path_buf();
    let components: Vec<_> = Path::new(relative.as_str()).components().collect();
    if components.is_empty() {
        return Err(StoreError::InvalidStagedWritePath);
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(StoreError::InvalidStagedWritePath);
        };
        current.push(name);
        let is_target = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(metadata) if !is_target && !metadata.is_dir() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && !is_target && create_parent =>
            {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(&current)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::InvalidStagedWritePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}

pub(super) fn hash_file_if_present(path: &Path) -> Result<Option<ContentHash>, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(StoreError::InvalidStagedWritePath)
        }
        Ok(_) => {
            let mut file = File::open(path)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(Some(ContentHash::sha256(&bytes)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn ensure_stage_file(
    root: &Path,
    command_id: CommandId,
    bytes: &[u8],
    new_hash: &ContentHash,
    relative: &ProjectRelativePath,
) -> Result<(), StoreError> {
    let directory = stage_directory(root, true)?;
    let stage = stage_path(root, command_id);
    match hash_file_if_present(&stage)? {
        Some(hash) if &hash == new_hash => return Ok(()),
        Some(_) => return Err(StoreError::StageFileConflict),
        None => {}
    }
    let target = checked_target_path(root, relative, false)?;
    if hash_file_if_present(&target)?.as_ref() == Some(new_hash) {
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options.open(&stage)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

pub(super) fn preserve_original(
    root: &Path,
    command_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
) -> Result<bool, StoreError> {
    let Some(target_hash) = hash_file_if_present(target)? else {
        return Ok(false);
    };
    if &target_hash != expected_hash {
        return Ok(false);
    }
    let backup = backup_path(root, command_id);
    if let Some(backup_hash) = hash_file_if_present(&backup)? {
        return Ok(&backup_hash == expected_hash);
    }
    let directory = stage_directory(root, false)?;
    let mut source = File::open(target)?;
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes)?;
    if ContentHash::sha256(&bytes) != *expected_hash {
        return Ok(false);
    }
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)?;
    destination.write_all(&bytes)?;
    destination.sync_all()?;
    File::open(directory)?.sync_all()?;
    Ok(true)
}

pub(super) fn staged_write_record(
    command_id: CommandId,
    path: ProjectRelativePath,
    status: FileWriteStatus,
    new_hash: ContentHash,
    observed_hash: Option<ContentHash>,
    conflict_reason: Option<FileWriteConflictReason>,
) -> StagedWriteRecord {
    StagedWriteRecord {
        command_id,
        path,
        status,
        new_hash,
        observed_hash,
        conflict_reason,
    }
}

pub(super) fn load_staged_write_record(
    transaction: &Transaction<'_>,
    command_id: CommandId,
) -> Result<StagedWriteRecord, StoreError> {
    let (path, new_hash, status, observed_hash, reason): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = transaction.query_row(
        "SELECT path,new_hash,status,observed_hash,conflict_reason FROM staged_writes WHERE command_id=?1",
        [command_id.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )?;
    Ok(staged_write_record(
        command_id,
        ProjectRelativePath::new(path)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        parse_file_write_status(status.as_deref().ok_or(StoreError::MalformedRecord)?)?,
        ContentHash::new(new_hash)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        observed_hash
            .map(ContentHash::new)
            .transpose()
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        reason
            .as_deref()
            .map(parse_file_write_conflict_reason)
            .transpose()?,
    ))
}

pub(super) fn file_write_status_text(status: FileWriteStatus) -> &'static str {
    match status {
        FileWriteStatus::Installed => "installed",
        FileWriteStatus::Conflict => "conflict",
        FileWriteStatus::MissingStage => "missing_stage",
        FileWriteStatus::CorruptStage => "corrupt_stage",
    }
}

pub(super) fn parse_file_write_status(value: &str) -> Result<FileWriteStatus, StoreError> {
    match value {
        "installed" => Ok(FileWriteStatus::Installed),
        "conflict" => Ok(FileWriteStatus::Conflict),
        "missing_stage" => Ok(FileWriteStatus::MissingStage),
        "corrupt_stage" => Ok(FileWriteStatus::CorruptStage),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn file_write_conflict_reason_text(reason: FileWriteConflictReason) -> &'static str {
    match reason {
        FileWriteConflictReason::TargetChanged => "target_changed",
        FileWriteConflictReason::PostInstallHashMismatch => "post_install_hash_mismatch",
        FileWriteConflictReason::ProjectRootChanged => "project_root_changed",
    }
}

pub(super) fn parse_file_write_conflict_reason(
    value: &str,
) -> Result<FileWriteConflictReason, StoreError> {
    match value {
        "target_changed" => Ok(FileWriteConflictReason::TargetChanged),
        "post_install_hash_mismatch" => Ok(FileWriteConflictReason::PostInstallHashMismatch),
        "project_root_changed" => Ok(FileWriteConflictReason::ProjectRootChanged),
        _ => Err(StoreError::MalformedRecord),
    }
}
