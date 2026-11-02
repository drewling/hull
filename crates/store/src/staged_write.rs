use super::execution::validate_operation_run;
use super::recovery_gate::{ProjectOperationRef, RecoveryRef};
use super::{
    Actor, AggregateId, CommandId, ContentHash, DomainEvent, FileWriteConflictReason,
    FileWriteReceipt, FileWriteStatus, OwnerFence, ProjectId, ProjectMutationAfterImage,
    ProjectRelativePath, RunContext, RunId, Scope, SeatId, StagedWriteRecord, Store, StoreError,
    Timestamp, append_event, ensure_no_project_human_control, load_run_context, parse_id,
    payload_hash, replay_receipt, save_receipt, validate_fence, validate_run_owner,
    validate_unblocked_pending_obligation,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub mod portable_source_write;

/// One path's expected before and after state in a durable multi-file patch journal.
#[derive(Clone, Debug)]
pub struct PatchRecoveryWrite {
    pub command_id: CommandId,
    pub path: ProjectRelativePath,
    pub before_hash: Option<ContentHash>,
    pub after_hash: Option<ContentHash>,
}

#[derive(Clone)]
struct PatchBatchRow {
    command_id: CommandId,
    backup_id: Option<CommandId>,
    run: RunId,
    root_identity: String,
    path: ProjectRelativePath,
    before_hash: Option<ContentHash>,
    after_hash: ContentHash,
    after_exists: bool,
    batch_size: usize,
    tool_round: i64,
}

struct PatchBackupOwnership {
    command_id: CommandId,
    backup_id: CommandId,
    batch_id: CommandId,
    run: RunId,
    root_identity: String,
    path: ProjectRelativePath,
    expected_hash: Option<ContentHash>,
    batch_size: usize,
    state: String,
}

fn remove_owned_file(path: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(StoreError::InvalidStagedWritePath)
        }
        Ok(_) => {
            fs::remove_file(path)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn validate_owned_file_for_removal(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(StoreError::InvalidStagedWritePath)
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn validate_owned_backup_for_cleanup(
    root: &Path,
    backup_id: CommandId,
    expected_hash: Option<&ContentHash>,
) -> Result<(), StoreError> {
    let actual = hash_file_if_present(&backup_path(root, backup_id))?;
    match (expected_hash, actual.as_ref()) {
        (Some(expected), Some(actual)) if expected == actual => Ok(()),
        (Some(_) | None, None) => Ok(()),
        _ => Err(StoreError::RecoveryRequired),
    }
}

fn mark_patch_batch_cleanup_pending(
    transaction: &Transaction<'_>,
    project: ProjectId,
    batch_id: CommandId,
    rows: &[PatchBatchRow],
) -> Result<(), StoreError> {
    let batch_size = i64::try_from(rows.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    for row in rows {
        let existing = transaction
            .query_row(
                "SELECT state,backup_id,root_identity,run_id,path,expected_hash,batch_size,batch_id,project_id
                   FROM patch_batch_backup_ownership WHERE command_id=?1",
                [row.command_id.to_string()],
                |record| {
                    Ok((
                        record.get::<_, String>(0)?,
                        record.get::<_, String>(1)?,
                        record.get::<_, String>(2)?,
                        record.get::<_, String>(3)?,
                        record.get::<_, String>(4)?,
                        record.get::<_, Option<String>>(5)?,
                        record.get::<_, i64>(6)?,
                        record.get::<_, String>(7)?,
                        record.get::<_, String>(8)?,
                    ))
                },
            )
            .optional()?;
        match existing {
            Some((
                state,
                backup_id,
                root_identity,
                run_id,
                path,
                expected_hash,
                size,
                existing_batch,
                existing_project,
            )) if state == "pending" => {
                let expected_backup = row.backup_id.unwrap_or(row.command_id).to_string();
                let expected_backup_hash = row.before_hash.as_ref().map(|hash| hash.as_str());
                if backup_id != expected_backup
                    || root_identity != row.root_identity
                    || run_id != row.run.to_string()
                    || path != row.path.as_str()
                    || expected_hash.as_deref() != expected_backup_hash
                    || usize::try_from(size).ok() != Some(row.batch_size)
                    || existing_batch != batch_id.to_string()
                    || existing_project != project.to_string()
                {
                    return Err(StoreError::RecoveryRequired);
                }
                let changed = transaction.execute(
                    "UPDATE patch_batch_backup_ownership SET state='cleanup_pending'
                     WHERE command_id=?1 AND project_id=?2 AND batch_id=?3 AND state='pending'",
                    params![
                        row.command_id.to_string(),
                        project.to_string(),
                        batch_id.to_string()
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::RecoveryRequired);
                }
            }
            None => {
                transaction.execute(
                    "INSERT INTO patch_batch_backup_ownership
                     (command_id,backup_id,project_id,root_identity,run_id,batch_id,path,
                      expected_hash,batch_size,state)
                     VALUES(?1,?1,?2,?3,?4,?5,?6,?7,?8,'cleanup_pending')",
                    params![
                        row.command_id.to_string(),
                        project.to_string(),
                        row.root_identity,
                        row.run.to_string(),
                        batch_id.to_string(),
                        row.path.as_str(),
                        row.before_hash.as_ref().map(ContentHash::as_str),
                        batch_size,
                    ],
                )?;
            }
            Some(_) => return Err(StoreError::RecoveryRequired),
        }
    }
    Ok(())
}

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
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                match builder.create(directory) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(directory)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::InvalidStagedWritePath);
                }
                #[cfg(unix)]
                File::open(directory)?.set_permissions(fs::Permissions::from_mode(0o700))?;
            }
            Ok(metadata) => {
                #[cfg(unix)]
                {
                    if metadata.file_type().is_symlink() || !metadata.is_dir() {
                        return Err(StoreError::InvalidStagedWritePath);
                    }
                    File::open(directory)?.set_permissions(fs::Permissions::from_mode(0o700))?;
                }
                #[cfg(not(unix))]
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

fn existing_stage_directory(root: &Path) -> Result<Option<PathBuf>, StoreError> {
    let hull = root.join(".hull");
    let staging = hull.join("staging");
    for directory in [&hull, &staging] {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(staging))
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

fn patch_stage_temp_path(target: &Path, command_id: CommandId) -> PathBuf {
    target
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".hull-apply-{command_id}.tmp"))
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
            Ok(Some(hash_reader(&mut file)?))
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
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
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
    preserve_original_with_backup_id(root, command_id, target, expected_hash)
}

fn preserve_original_with_backup_id(
    root: &Path,
    backup_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
) -> Result<bool, StoreError> {
    let Some(target_hash) = hash_file_if_present(target)? else {
        return Ok(false);
    };
    if &target_hash != expected_hash {
        return Ok(false);
    }
    let directory = stage_directory(root, true)?;
    let backup = backup_path(root, backup_id);
    if let Some(backup_hash) = hash_file_if_present(&backup)? {
        return Ok(&backup_hash == expected_hash);
    }
    let mut created_backup = false;
    let copy_result = (|| {
        let target_permissions = fs::metadata(target)?.permissions();
        let mut source = File::open(target)?;
        let mut destination = create_private_file(&backup)?;
        created_backup = true;
        let hash = copy_and_hash(&mut source, &mut destination)?;
        destination.set_permissions(target_permissions)?;
        destination.sync_all()?;
        Ok(hash)
    })();
    match copy_result {
        Ok(hash) if hash == *expected_hash => {}
        Ok(_) => {
            fs::remove_file(&backup)?;
            return Ok(false);
        }
        Err(error) => {
            if created_backup {
                match fs::remove_file(&backup) {
                    Ok(()) => {}
                    Err(cleanup) if cleanup.kind() == std::io::ErrorKind::NotFound => {}
                    Err(cleanup) => return Err(cleanup.into()),
                }
            }
            return Err(error);
        }
    }
    File::open(directory)?.sync_all()?;
    Ok(true)
}

fn create_private_file(path: &Path) -> Result<File, StoreError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn hash_reader(reader: &mut impl Read) -> Result<ContentHash, StoreError> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    content_hash(digest.finalize())
}

fn copy_and_hash(
    reader: &mut impl Read,
    writer: &mut impl Write,
) -> Result<ContentHash, StoreError> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        digest.update(&buffer[..read]);
    }
    content_hash(digest.finalize())
}

#[cfg(test)]
fn restore_patch_backup(
    root: &Path,
    command_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    restore_patch_backup_for_id(root, command_id, target, expected_hash)
}

fn restore_patch_backup_for_id(
    root: &Path,
    backup_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    restore_patch_backup_with_backup_and_temp_id(
        root,
        backup_id,
        target,
        expected_hash,
        CommandId::new(),
    )
}

#[cfg(test)]
fn restore_patch_backup_with_temp_id(
    root: &Path,
    command_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
    temp_id: CommandId,
) -> Result<(), StoreError> {
    restore_patch_backup_with_backup_and_temp_id(root, command_id, target, expected_hash, temp_id)
}

fn restore_patch_backup_with_backup_and_temp_id(
    root: &Path,
    backup_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
    temp_id: CommandId,
) -> Result<(), StoreError> {
    let backup = backup_path(root, backup_id);
    if hash_file_if_present(&backup)?.as_ref() != Some(expected_hash) {
        return Err(StoreError::RecoveryRequired);
    }
    let bytes = fs::read(&backup)?;
    let parent = target.parent().ok_or(StoreError::InvalidStagedWritePath)?;
    let (temporary, mut file) = create_recovery_temp(parent, temp_id)?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.set_permissions(fs::metadata(&backup)?.permissions())?;
        file.sync_all()?;
        fs::rename(&temporary, target)?;
        sync_parent_directory(target)?;
        Ok::<_, StoreError>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_recovery_temp(parent: &Path, id: CommandId) -> Result<(PathBuf, File), StoreError> {
    let temporary = parent.join(format!(".hull-recover-{id}.tmp"));
    let file = create_private_file(&temporary)?;
    Ok((temporary, file))
}

fn sync_parent_directory(target: &Path) -> Result<(), StoreError> {
    let parent = target.parent().ok_or(StoreError::InvalidStagedWritePath)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn content_hash(digest: impl AsRef<[u8]>) -> Result<ContentHash, StoreError> {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in digest.as_ref() {
        encoded.push(char::from(HEX[usize::from(*byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(*byte & 0x0f)]));
    }
    ContentHash::new(encoded)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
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
        FileWriteConflictReason::SourceRevisionChanged => "source_revision_changed",
    }
}

pub(super) fn parse_file_write_conflict_reason(
    value: &str,
) -> Result<FileWriteConflictReason, StoreError> {
    match value {
        "target_changed" => Ok(FileWriteConflictReason::TargetChanged),
        "post_install_hash_mismatch" => Ok(FileWriteConflictReason::PostInstallHashMismatch),
        "project_root_changed" => Ok(FileWriteConflictReason::ProjectRootChanged),
        "source_revision_changed" => Ok(FileWriteConflictReason::SourceRevisionChanged),
        _ => Err(StoreError::MalformedRecord),
    }
}

struct StagedWriteIntent {
    command_id: CommandId,
    project: ProjectId,
    root_identity: String,
    run: RunId,
    path: ProjectRelativePath,
    expected_hash: Option<ContentHash>,
    new_hash: ContentHash,
    scope: Scope,
    owner_fence: OwnerFence,
    undo_unavailable_round_id: Option<i64>,
    source_seat: Option<SeatId>,
    settled: Option<StagedWriteRecord>,
}

struct StagedWriteInstallOutcome {
    status: FileWriteStatus,
    observed_hash: Option<ContentHash>,
    conflict_reason: Option<FileWriteConflictReason>,
}

type StagedWriteIntentRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

impl Store {
    /// Persists a complete patch-call journal and durable before-images before target installation.
    ///
    /// # Errors
    /// Returns an error when the project/run/fence is invalid, a target no longer matches its
    /// recorded before-image, a batch is already pending, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_project_patch_batch(
        &self,
        batch_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        tool_round: u64,
        writes: &[PatchRecoveryWrite],
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        if writes.is_empty() || writes.len() > 10_000 || tool_round == 0 {
            return Err(StoreError::LimitExceeded);
        }
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter_run(self, run)?;
        let root = canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        let batch_size = i64::try_from(writes.len())
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let empty_hash = ContentHash::sha256(b"");
        let backup_ids = writes.iter().map(|_| CommandId::new()).collect::<Vec<_>>();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            let has_pending_batch: bool = transaction.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM staged_writes
                      WHERE project_id=?1 AND state='pending' AND recovery_batch_id IS NOT NULL
                     UNION ALL
                     SELECT 1 FROM patch_batch_backup_ownership
                      WHERE project_id=?1 AND state IN ('preparing','pending')
                 )",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if has_pending_batch {
                return Err(StoreError::RecoveryRequired);
            }
            let stage = stage_directory(&root, true)?;
            let mut seen = std::collections::HashSet::with_capacity(writes.len());
            for (write, backup_id) in writes.iter().zip(&backup_ids) {
                if !seen.insert(write.path.as_str()) {
                    return Err(StoreError::InvalidProjectMutation);
                }
                let target = checked_target_path(&root, &write.path, false)?;
                let stage_temp = patch_stage_temp_path(&target, write.command_id);
                match fs::symlink_metadata(&stage_temp) {
                    Ok(_) => return Err(StoreError::RecoveryRequired),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                match fs::symlink_metadata(backup_path(&root, *backup_id)) {
                    Ok(_) => return Err(StoreError::RecoveryRequired),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                if hash_file_if_present(&target)? != write.before_hash {
                    return Err(StoreError::RecoveryRequired);
                }
            }
            File::open(stage)?.sync_all()?;
            for (write, backup_id) in writes.iter().zip(&backup_ids) {
                transaction.execute(
                    "INSERT INTO patch_batch_backup_ownership
                     (command_id,backup_id,project_id,root_identity,run_id,batch_id,path,
                      expected_hash,batch_size,state)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'preparing')",
                    params![
                        write.command_id.to_string(),
                        backup_id.to_string(),
                        project.to_string(),
                        root_identity,
                        run.to_string(),
                        batch_id.to_string(),
                        write.path.as_str(),
                        write.before_hash.as_ref().map(ContentHash::as_str),
                        batch_size,
                    ],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })?;

        for (write, backup_id) in writes.iter().zip(&backup_ids) {
            if let Some(expected) = &write.before_hash
                && !preserve_original_with_backup_id(
                    &root,
                    *backup_id,
                    &checked_target_path(&root, &write.path, false)?,
                    expected,
                )?
            {
                return Err(StoreError::RecoveryRequired);
            }
        }
        let stage = stage_directory(&root, false)?;
        File::open(stage)?.sync_all()?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            let reservation_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM patch_batch_backup_ownership
                 WHERE project_id=?1 AND run_id=?2 AND batch_id=?3
                   AND root_identity=?4 AND state='preparing'",
                params![project.to_string(), run.to_string(), batch_id.to_string(), root_identity],
                |row| row.get(0),
            )?;
            if usize::try_from(reservation_count).ok() != Some(writes.len()) {
                return Err(StoreError::RecoveryRequired);
            }
            for write in writes {
                let after_exists = write.after_hash.is_some();
                let new_hash = write
                    .after_hash
                    .as_ref()
                    .map_or_else(|| empty_hash.as_str(), ContentHash::as_str);
                transaction.execute(
                    "INSERT INTO staged_writes
                     (command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,
                      recovery_batch_id,recovery_batch_size,recovery_after_exists,recovery_tool_round)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9,?10,?11)",
                    params![
                        write.command_id.to_string(), project.to_string(), root_identity,
                        run.to_string(), write.path.as_str(),
                        write.before_hash.as_ref().map(ContentHash::as_str), new_hash,
                        batch_id.to_string(), batch_size, after_exists, round,
                    ],
                )?;
            }
            let activated = transaction.execute(
                "UPDATE patch_batch_backup_ownership SET state='pending'
                 WHERE project_id=?1 AND run_id=?2 AND batch_id=?3
                   AND root_identity=?4 AND state='preparing'",
                params![project.to_string(), run.to_string(), batch_id.to_string(), root_identity],
            )?;
            if activated != writes.len() {
                return Err(StoreError::RecoveryRequired);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Atomically records the final undo after-images and retires a successfully installed batch.
    ///
    /// # Errors
    /// Returns an error if the fence, run, journal, snapshot paths, or durable database update is
    /// invalid. Once database settlement commits, temporary-file cleanup is best-effort.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_project_patch_batch(
        &self,
        batch_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        after_images: &[ProjectMutationAfterImage],
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter_run(self, run)?;
        let root = canonical_project_root(project_root.as_ref())?;
        let rows = self.patch_batch_rows(batch_id, project)?;
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        let row_paths = rows
            .iter()
            .map(|row| row.path.as_str())
            .collect::<std::collections::HashSet<_>>();
        let image_paths = after_images
            .iter()
            .map(|image| image.path.as_str())
            .collect::<std::collections::HashSet<_>>();
        if rows
            .iter()
            .any(|row| row.run != run || row.root_identity != root.to_string_lossy())
            || row_paths != image_paths
        {
            return Err(StoreError::InvalidProjectMutation);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            let count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM staged_writes WHERE project_id=?1 AND run_id=?2 AND recovery_batch_id=?3 AND state='pending' AND recovery_tool_round=?4",
                params![project.to_string(), run.to_string(), batch_id.to_string(), round],
                |row| row.get(0),
            )?;
            if count == 0 || usize::try_from(count).ok() != Some(after_images.len()) {
                return Err(StoreError::InvalidProjectMutation);
            }
            for image in after_images {
                let changed = transaction.execute(
                    "UPDATE project_mutation_snapshots SET after_hash=?1,state='installed'
                     WHERE round_id=(SELECT id FROM project_mutation_rounds
                       WHERE project_id=?2 AND seat_id=?3 AND run_id=?4 AND tool_round=?5)
                       AND path=?6",
                    params![image.after_hash.as_ref().map(ContentHash::as_str),
                        project.to_string(), seat.to_string(), run.to_string(), round, image.path.as_str()],
                )?;
                if changed != 1 {
                    return Err(StoreError::InvalidProjectMutation);
                }
            }
            mark_patch_batch_cleanup_pending(&transaction, project, batch_id, &rows)?;
            transaction.execute(
                "DELETE FROM staged_writes WHERE project_id=?1 AND run_id=?2 AND recovery_batch_id=?3 AND state='pending'",
                params![project.to_string(), run.to_string(), batch_id.to_string()],
            )?;
            transaction.commit()?;
            let _ = Self::cleanup_settled_patch_batch(connection, &rows, &root, project, batch_id);
            Ok(())
        })?;
        Ok(())
    }

    /// Retires a batch after Runtime has verified that every touched file is back in its before state.
    ///
    /// # Errors
    /// Returns an error if the owner fence, target state, or database retirement is invalid.
    pub fn retire_project_patch_batch(
        &self,
        batch_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        self.retire_project_patch_batch_inner(
            batch_id,
            project_root.as_ref(),
            project,
            run,
            Some(fence),
            Some(operation),
        )
    }

    fn retire_project_patch_batch_under_recovery(
        &self,
        batch_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        recovery: &RecoveryRef,
    ) -> Result<(), StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        self.retire_project_patch_batch_inner(
            batch_id,
            project_root.as_ref(),
            project,
            run,
            None,
            None,
        )
    }

    fn retire_project_patch_batch_inner(
        &self,
        batch_id: CommandId,
        project_root: &Path,
        project: ProjectId,
        run: RunId,
        fence: Option<OwnerFence>,
        operation: Option<&ProjectOperationRef>,
    ) -> Result<(), StoreError> {
        if operation.is_some_and(|operation| operation.project() != project) {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation
            .map(|operation| operation.enter_run(self, run))
            .transpose()?;
        let rows = self.patch_batch_rows(batch_id, project)?;
        if rows.is_empty() {
            return Ok(());
        }
        let root = canonical_project_root(project_root)?;
        if rows
            .iter()
            .any(|row| row.run != run || row.root_identity != root.to_string_lossy())
        {
            return Err(StoreError::MalformedRecord);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(fence) = fence {
                validate_fence(&transaction, fence)?;
                validate_run_owner(&transaction, run, project, fence)?;
            }
            let count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM staged_writes WHERE project_id=?1 AND run_id=?2 AND recovery_batch_id=?3 AND state='pending'",
                params![project.to_string(), run.to_string(), batch_id.to_string()],
                |row| row.get(0),
            )?;
            if usize::try_from(count).ok() != Some(rows.len()) {
                return Err(StoreError::RecoveryRequired);
            }
            if rows.iter().any(|row| {
                checked_target_path(&root, &row.path, false)
                    .and_then(|target| hash_file_if_present(&target))
                    .map_or(true, |current| current != row.before_hash)
            }) {
                return Err(StoreError::RecoveryRequired);
            }
            for row in &rows {
                transaction.execute(
                    "DELETE FROM project_mutation_snapshots WHERE state='pending' AND path=?1
                     AND round_id=(SELECT id FROM project_mutation_rounds WHERE project_id=?2 AND run_id=?3 AND tool_round=?4)",
                    params![row.path.as_str(), project.to_string(), run.to_string(), row.tool_round],
                )?;
            }
            mark_patch_batch_cleanup_pending(&transaction, project, batch_id, &rows)?;
            transaction.execute(
                "DELETE FROM staged_writes WHERE project_id=?1 AND run_id=?2 AND recovery_batch_id=?3",
                params![project.to_string(), run.to_string(), batch_id.to_string()],
            )?;
            transaction.commit()?;
            let _ = Self::cleanup_settled_patch_batch(connection, &rows, &root, project, batch_id);
            Ok(())
        })?;
        Ok(())
    }

    /// Rolls back every pending patch batch before ordinary staged-write reconciliation.
    ///
    /// # Errors
    /// Returns an error for malformed or oversized journals, targets outside the recorded before
    /// and after states, missing/corrupt backups, filesystem failures, or invalid recovery leases.
    // Keep validation, restoration, and retirement ordered together: no restore may precede any
    // journal, snapshot, or durable backup-owner preflight.
    #[allow(clippy::too_many_lines)]
    pub fn recover_project_patch_batches(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        max_records: usize,
        recovery: &RecoveryRef,
    ) -> Result<usize, StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let batches = self.pending_patch_batch_ids(project, max_records)?;
        let mut preflight = Vec::with_capacity(batches.len());
        let mut batch_snapshot_keys = std::collections::HashSet::new();
        for batch_id in batches {
            let rows = self.patch_batch_rows(batch_id, project)?;
            if rows.is_empty() {
                return Err(StoreError::MalformedRecord);
            }
            let first = &rows[0];
            if rows.len() != first.batch_size
                || rows
                    .iter()
                    .map(|row| row.path.as_str())
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != rows.len()
                || rows.iter().any(|row| {
                    row.batch_size != first.batch_size
                        || row.run != first.run
                        || row.root_identity != first.root_identity
                        || row.tool_round != first.tool_round
                })
                || first.root_identity != root.to_string_lossy()
            {
                return Err(StoreError::MalformedRecord);
            }
            for row in &rows {
                let key = (
                    row.run.to_string(),
                    row.tool_round,
                    row.root_identity.clone(),
                    row.path.as_str().to_owned(),
                    row.before_hash
                        .as_ref()
                        .map(|hash| hash.as_str().to_owned()),
                );
                if !batch_snapshot_keys.insert(key) {
                    return Err(StoreError::MalformedRecord);
                }
            }
            let mut targets = Vec::with_capacity(rows.len());
            for row in &rows {
                let target = checked_target_path(&root, &row.path, false)?;
                let current = hash_file_if_present(&target)?;
                let backup_id = row.backup_id.unwrap_or(row.command_id);
                validate_owned_backup_for_cleanup(&root, backup_id, row.before_hash.as_ref())?;
                validate_owned_file_for_removal(&patch_stage_temp_path(&target, row.command_id))?;
                let before = current == row.before_hash;
                let after = if row.after_exists {
                    current.as_ref() == Some(&row.after_hash)
                } else {
                    current.is_none()
                };
                if !before && !after {
                    return Err(StoreError::RecoveryRequired);
                }
                if after
                    && !before
                    && let Some(expected) = &row.before_hash
                {
                    let backup = backup_path(&root, row.backup_id.unwrap_or(row.command_id));
                    if hash_file_if_present(&backup)?.as_ref() != Some(expected) {
                        return Err(StoreError::RecoveryRequired);
                    }
                }
                targets.push((target, before));
            }
            preflight.push((batch_id, first.run, rows, targets));
        }
        self.preflight_pending_patch_snapshots(project, max_records, &batch_snapshot_keys)?;
        let pending_rows = preflight
            .iter()
            .flat_map(|(batch_id, _, rows, _)| rows.iter().map(|row| (*batch_id, row.clone())))
            .collect::<Vec<_>>();
        let backup_ownership =
            self.preflight_owned_patch_backups(&root, project, max_records, &pending_rows)?;

        let mut recovered = 0;
        for (batch_id, run, rows, targets) in preflight {
            for (row, (target, already_before)) in rows.iter().zip(&targets) {
                if *already_before {
                    continue;
                }
                if let Some(expected) = &row.before_hash {
                    restore_patch_backup_for_id(
                        &root,
                        row.backup_id.unwrap_or(row.command_id),
                        target,
                        expected,
                    )?;
                } else {
                    fs::remove_file(target)?;
                    sync_parent_directory(target)?;
                }
            }
            self.retire_project_patch_batch_under_recovery(
                batch_id, &root, project, run, recovery,
            )?;
            recovered += 1;
        }
        self.cleanup_preflighted_patch_backups(&root, project, &backup_ownership)?;
        Ok(recovered)
    }

    fn preflight_pending_patch_snapshots(
        &self,
        project: ProjectId,
        max_records: usize,
        batch_snapshot_keys: &std::collections::HashSet<(
            String,
            i64,
            String,
            String,
            Option<String>,
        )>,
    ) -> Result<(), StoreError> {
        let query_limit = i64::try_from(max_records.saturating_add(1))
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let project_text = project.to_string();
            let mut statement = connection.prepare(
                "SELECT r.run_id,r.seat_id,r.tool_round,r.root_identity,s.path,
                        s.before_hash,s.after_hash,run.owner_seat
                   FROM project_mutation_snapshots s
                   JOIN project_mutation_rounds r ON r.id=s.round_id
                   JOIN runs run ON run.project_id=r.project_id AND run.id=r.run_id
                  WHERE r.project_id=?1 AND s.state='pending'
                  ORDER BY s.id LIMIT ?2",
            )?;
            let rows = statement.query_map(params![project_text, query_limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })?;
            let mut snapshots = Vec::new();
            for row in rows {
                if snapshots.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                snapshots.push(row?);
            }

            for (run, seat, tool_round, root, path, before_hash, after_hash, run_owner) in snapshots
            {
                let key = (run, tool_round, root, path, before_hash);
                if seat != run_owner || after_hash.is_some() || !batch_snapshot_keys.contains(&key)
                {
                    return Err(StoreError::RecoveryRequired);
                }
            }
            Ok(())
        })
    }

    fn pending_patch_batch_ids(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<CommandId>, StoreError> {
        let max_pending = i64::try_from(max_records)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let pending_count: i64 = connection.query_row(
                "SELECT COUNT(*) FROM staged_writes
                 WHERE project_id=?1 AND state='pending' AND recovery_batch_id IS NOT NULL",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if pending_count > max_pending {
                return Err(StoreError::LimitExceeded);
            }
            let mut statement = connection.prepare(
                "SELECT DISTINCT recovery_batch_id FROM staged_writes
                 WHERE project_id=?1 AND state='pending' AND recovery_batch_id IS NOT NULL
                 ORDER BY recovery_batch_id LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    i64::try_from(max_records + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
                ],
                |row| row.get::<_, String>(0),
            )?;
            let mut ids = Vec::new();
            for row in rows {
                if ids.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                ids.push(parse_id::<CommandId>(&row?)?);
            }
            Ok(ids)
        })
    }

    fn patch_batch_rows(
        &self,
        batch_id: CommandId,
        project: ProjectId,
    ) -> Result<Vec<PatchBatchRow>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT staged_writes.command_id,staged_writes.run_id,staged_writes.root_identity,
                        staged_writes.path,staged_writes.expected_hash,staged_writes.new_hash,
                        staged_writes.recovery_after_exists,staged_writes.recovery_batch_size,
                        staged_writes.recovery_tool_round,
                        backup.backup_id
                 FROM staged_writes
                 LEFT JOIN patch_batch_backup_ownership backup
                   ON backup.command_id=staged_writes.command_id AND backup.state='pending'
                 WHERE staged_writes.project_id=?1
                   AND staged_writes.recovery_batch_id=?2 AND staged_writes.state='pending'
                 ORDER BY staged_writes.rowid",
            )?;
            let raw = statement
                .query_map(params![project.to_string(), batch_id.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, bool>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            raw.into_iter()
                .map(
                    |(
                        command,
                        run,
                        root_identity,
                        path,
                        before,
                        after,
                        after_exists,
                        size,
                        round,
                        backup_id,
                    )| {
                        Ok(PatchBatchRow {
                            command_id: parse_id(&command)?,
                            backup_id: backup_id.map(|id| parse_id(&id)).transpose()?,
                            run: parse_id(&run)?,
                            root_identity,
                            path: ProjectRelativePath::new(path).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })?,
                            before_hash: before.map(ContentHash::new).transpose().map_err(
                                |source| StoreError::caused(StoreError::MalformedRecord, source),
                            )?,
                            after_hash: ContentHash::new(after).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })?,
                            after_exists,
                            batch_size: usize::try_from(size.ok_or(StoreError::MalformedRecord)?)
                                .map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })?,
                            tool_round: round.ok_or(StoreError::MalformedRecord)?,
                        })
                    },
                )
                .collect()
        })
    }

    fn cleanup_patch_batch_files(rows: &[PatchBatchRow], root: &Path) -> Result<(), StoreError> {
        let Some(directory) = existing_stage_directory(root)? else {
            return Ok(());
        };
        for row in rows {
            let path = backup_path(root, row.backup_id.unwrap_or(row.command_id));
            remove_owned_file(&path)?;
        }
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    fn cleanup_patch_stage_files(rows: &[PatchBatchRow], root: &Path) -> Result<(), StoreError> {
        for row in rows {
            let target = checked_target_path(root, &row.path, false)?;
            let path = patch_stage_temp_path(&target, row.command_id);
            remove_owned_file(&path)?;
            if path.parent().is_some_and(Path::is_dir) {
                sync_parent_directory(&path)?;
            }
        }
        Ok(())
    }

    fn cleanup_settled_patch_batch(
        connection: &mut Connection,
        rows: &[PatchBatchRow],
        root: &Path,
        project: ProjectId,
        batch_id: CommandId,
    ) -> Result<(), StoreError> {
        for row in rows {
            validate_owned_backup_for_cleanup(
                root,
                row.backup_id.unwrap_or(row.command_id),
                row.before_hash.as_ref(),
            )?;
        }
        Self::cleanup_patch_stage_files(rows, root)?;
        Self::cleanup_patch_batch_files(rows, root)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = transaction.execute(
            "DELETE FROM patch_batch_backup_ownership
             WHERE project_id=?1 AND batch_id=?2 AND root_identity=?3
               AND state='cleanup_pending'",
            params![
                project.to_string(),
                batch_id.to_string(),
                root.to_string_lossy()
            ],
        )?;
        if removed != rows.len() {
            return Err(StoreError::RecoveryRequired);
        }
        transaction.commit()?;
        Ok(())
    }

    // This validator deliberately completes every ownership and filesystem check before recovery
    // mutates a target, so keep the complete preflight visible as one phase.
    #[allow(clippy::too_many_lines)]
    fn preflight_owned_patch_backups(
        &self,
        root: &Path,
        project: ProjectId,
        max_records: usize,
        pending_rows: &[(CommandId, PatchBatchRow)],
    ) -> Result<Vec<PatchBackupOwnership>, StoreError> {
        let limit = i64::try_from(max_records.saturating_add(1))
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let ownership = self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT command_id,backup_id,batch_id,run_id,root_identity,path,expected_hash,batch_size,state
                 FROM patch_batch_backup_ownership WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(params![project.to_string(), limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                ))
            })?;
            let mut ownership = Vec::new();
            for row in rows {
                if ownership.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                let (command, backup, batch, run, root, path, expected, size, state) = row?;
                ownership.push(PatchBackupOwnership {
                    command_id: parse_id(&command)?,
                    backup_id: parse_id(&backup)?,
                    batch_id: parse_id(&batch)?,
                    run: parse_id(&run)?,
                    root_identity: root,
                    path: ProjectRelativePath::new(path)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    expected_hash: expected
                        .map(ContentHash::new)
                        .transpose()
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    batch_size: usize::try_from(size)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    state,
                });
            }
            Ok(ownership)
        })?;
        if ownership.is_empty() {
            return Ok(ownership);
        }

        let root_identity = root.to_string_lossy();
        let mut groups = std::collections::HashMap::<CommandId, Vec<&PatchBackupOwnership>>::new();
        let _stage_directory = existing_stage_directory(root)?;
        for record in &ownership {
            if record.root_identity != root_identity {
                return Err(StoreError::RecoveryRequired);
            }
            groups.entry(record.batch_id).or_default().push(record);
        }
        for records in groups.values() {
            let first = records.first().ok_or(StoreError::MalformedRecord)?;
            if records.len() != first.batch_size
                || records
                    .iter()
                    .map(|record| record.path.as_str())
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != records.len()
                || records.iter().any(|record| {
                    record.batch_size != first.batch_size
                        || record.state != first.state
                        || record.root_identity != first.root_identity
                })
            {
                return Err(StoreError::MalformedRecord);
            }
        }
        for record in &ownership {
            validate_owned_backup_for_cleanup(
                root,
                record.backup_id,
                record.expected_hash.as_ref(),
            )?;
            match record.state.as_str() {
                "preparing" => {
                    if self.has_staged_write(record.command_id)? {
                        return Err(StoreError::RecoveryRequired);
                    }
                    let target = checked_target_path(root, &record.path, false)?;
                    if hash_file_if_present(&target)? != record.expected_hash {
                        return Err(StoreError::RecoveryRequired);
                    }
                }
                "cleanup_pending" => {
                    if self.has_staged_write(record.command_id)? {
                        return Err(StoreError::RecoveryRequired);
                    }
                    let target = checked_target_path(root, &record.path, false)?;
                    validate_owned_file_for_removal(&patch_stage_temp_path(
                        &target,
                        record.command_id,
                    ))?;
                }
                "pending" => {
                    let Some((batch_id, row)) = pending_rows
                        .iter()
                        .find(|(_, row)| row.command_id == record.command_id)
                    else {
                        return Err(StoreError::RecoveryRequired);
                    };
                    if record.batch_id != *batch_id
                        || record.backup_id != row.backup_id.unwrap_or(row.command_id)
                        || record.run != row.run
                        || record.root_identity != row.root_identity
                        || record.path != row.path
                        || record.expected_hash != row.before_hash
                        || record.batch_size != row.batch_size
                    {
                        return Err(StoreError::RecoveryRequired);
                    }
                    let target = checked_target_path(root, &record.path, false)?;
                    validate_owned_file_for_removal(&patch_stage_temp_path(
                        &target,
                        record.command_id,
                    ))?;
                }
                _ => return Err(StoreError::MalformedRecord),
            }
        }

        Ok(ownership)
    }

    fn has_staged_write(&self, command_id: CommandId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM staged_writes WHERE command_id=?1)",
                [command_id.to_string()],
                |row| row.get(0),
            )?)
        })
    }

    fn cleanup_preflighted_patch_backups(
        &self,
        root: &Path,
        project: ProjectId,
        ownership: &[PatchBackupOwnership],
    ) -> Result<(), StoreError> {
        if ownership.is_empty() {
            return Ok(());
        }
        let root_identity = root.to_string_lossy();
        for record in ownership {
            if record.state == "cleanup_pending" || record.state == "pending" {
                let target = checked_target_path(root, &record.path, false)?;
                let stage_temp = patch_stage_temp_path(&target, record.command_id);
                remove_owned_file(&stage_temp)?;
                if stage_temp.parent().is_some_and(Path::is_dir) {
                    sync_parent_directory(&stage_temp)?;
                }
            }
            remove_owned_file(&backup_path(root, record.backup_id))?;
        }
        if let Some(staging) = existing_stage_directory(root)? {
            File::open(staging)?.sync_all()?;
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for record in ownership {
                let state = match record.state.as_str() {
                    "preparing" => "preparing",
                    "cleanup_pending" | "pending" => "cleanup_pending",
                    _ => return Err(StoreError::MalformedRecord),
                };
                let removed = transaction.execute(
                    "DELETE FROM patch_batch_backup_ownership
                     WHERE command_id=?1 AND project_id=?2 AND root_identity=?3 AND state=?4",
                    params![
                        record.command_id.to_string(),
                        project.to_string(),
                        root_identity.as_ref(),
                        state,
                    ],
                )?;
                if removed > 1 || (record.state != "pending" && removed != 1) {
                    return Err(StoreError::RecoveryRequired);
                }
            }
            let remaining: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM patch_batch_backup_ownership
                 WHERE project_id=?1 AND root_identity=?2",
                params![project.to_string(), root_identity.as_ref()],
                |row| row.get(0),
            )?;
            if remaining != 0 {
                return Err(StoreError::RecoveryRequired);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Persists a write intent and its command receipt before creating the stage file.
    ///
    /// The operation reference must belong to the same project and run and remain backed by its
    /// owning permit for the complete call, including stage-file creation.
    ///
    /// # Errors
    ///
    /// Returns a typed store error for invalid roots/paths, stale fences, command conflicts, or
    /// filesystem/database failures.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_staged_write(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        bytes: &[u8],
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_inner(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            bytes,
            fence,
            operation,
            None,
            None,
        )
    }

    /// Prepares a staged write whose successful installation invalidates this mutation round's
    /// undo snapshots. The marker is bound to the staged-write receipt and only applied when the
    /// durable write settlement records `Installed`.
    ///
    /// # Errors
    /// Returns the same authorization, validation, persistence, and filesystem errors as
    /// [`Store::prepare_staged_write`], including when the referenced mutation round is missing.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_staged_write_for_mutation_round(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        bytes: &[u8],
        fence: OwnerFence,
        operation: &ProjectOperationRef,
        tool_round: u64,
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_inner(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            bytes,
            fence,
            operation,
            Some(tool_round),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(
        clippy::too_many_lines,
        reason = "Preparation must validate ownership, source revision, journal and staging in one transaction."
    )]
    pub(super) fn prepare_staged_write_inner(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        bytes: &[u8],
        fence: OwnerFence,
        operation: &ProjectOperationRef,
        undo_unavailable_tool_round: Option<u64>,
        source_seat: Option<SeatId>,
    ) -> Result<FileWriteReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, run)?;
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let new_hash = ContentHash::sha256(bytes);
        let payload_hash = payload_hash(
            "prepare_staged_write",
            &(
                &root_identity,
                project,
                run,
                &path,
                &expected_hash,
                &new_hash,
                fence,
                undo_unavailable_tool_round,
                source_seat,
            ),
        )?;
        let receipt = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_operation_run(&transaction, run, project)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                let stored_root: String = transaction.query_row(
                    "SELECT root_identity FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| row.get(0),
                )?;
                if stored_root != root_identity {
                    return Err(StoreError::CommandPayloadConflict);
                }
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            if let Some(seat) = source_seat {
                if expected_hash.is_none() || !super::project_lead::lead_matches(&transaction, project, fence.seat)? {
                    return Err(StoreError::ProjectLeadUnavailable);
                }
                portable_source_write::validate_expected_source(
                    &transaction,
                    project,
                    seat,
                    &path,
                    expected_hash.as_ref().ok_or(StoreError::MalformedRecord)?,
                )?;
            }
            let context_json: String = transaction.query_row(
                "SELECT context_json FROM runs WHERE id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let context: RunContext = serde_json::from_str(&context_json)?;
            let record_scope = context.scope;
            validate_unblocked_pending_obligation(&transaction, context.task, fence.seat)?;
            let undo_unavailable_round_id = match undo_unavailable_tool_round {
                Some(tool_round) => {
                    let tool_round = i64::try_from(tool_round)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                    let round_id: Option<i64> = transaction
                        .query_row(
                            "SELECT id FROM project_mutation_rounds
                              WHERE project_id=?1 AND run_id=?2 AND seat_id=?3 AND tool_round=?4
                                AND state='available'",
                            params![project.to_string(), run.to_string(), fence.seat.to_string(), tool_round],
                            |row| row.get(0),
                        )
                        .optional()?;
                    Some(round_id.ok_or(StoreError::InvalidProjectMutation)?)
                }
                None => None,
            };
            transaction.execute(
                "INSERT INTO staged_writes(command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,undo_unavailable_round_id,source_entity_kind,source_entity_id) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9,?10)",
                params![
                    command_id.to_string(),
                    project.to_string(),
                    root_identity,
                    run.to_string(),
                    path.as_str(),
                    expected_hash.as_ref().map(ContentHash::as_str),
                    new_hash.as_str(),
                    undo_unavailable_round_id,
                    source_seat.map(|_| "seat"),
                    source_seat.map(|seat| seat.to_string()),
                ],
            )?;
            append_event(
                &transaction,
                &record_scope,
                AggregateId::Run(run),
                1,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::FileWriteIntent {
                    path: path.clone(),
                    expected_hash,
                    new_hash: new_hash.clone(),
                },
            )?;
            let receipt = FileWriteReceipt {
                command_id,
                path,
                new_hash,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })?;
        ensure_stage_file(&root, command_id, bytes, &receipt.new_hash, &receipt.path)?;
        Ok(receipt)
    }

    /// Installs one prepared write after checking its pinned root, stage and prior target hash.
    ///
    /// The expected-hash check and rename are separate filesystem operations. A concurrent writer
    /// can still race that interval, so installed bytes are hashed again and any discrepancy is
    /// surfaced as a conflict rather than claimed as a successful installation.
    /// The operation reference remains counted through filesystem work and durable settlement.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown write command, stale owner fence, invalid project root,
    /// filesystem failure, corrupt staging metadata, or database failure.
    pub fn install_staged_write(
        &self,
        project_root: impl AsRef<Path>,
        command_id: CommandId,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<StagedWriteRecord, StoreError> {
        let _project_use = operation.enter(self, operation.project())?;
        let intent = self.staged_write_intent(command_id)?;
        if intent.project != operation.project() {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _run_use = operation.enter_run(self, intent.run)?;
        #[cfg(test)]
        staged_write_install_pause::wait(operation.project(), intent.run);
        self.install_staged_write_internal(
            project_root.as_ref(),
            command_id,
            fence,
            false,
            Some(operation),
        )
    }

    fn install_staged_write_internal(
        &self,
        project_root: &Path,
        command_id: CommandId,
        fence: OwnerFence,
        use_recorded_owner: bool,
        operation: Option<&ProjectOperationRef>,
    ) -> Result<StagedWriteRecord, StoreError> {
        let intent = self.staged_write_intent(command_id)?;
        if let Some(record) = intent.settled {
            return Ok(record);
        }
        let root = canonical_project_root(project_root)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(operation) = operation {
                validate_operation_run(&transaction, intent.run, operation.project())?;
                let persisted_scope: Option<(String, String)> = transaction
                    .query_row(
                        "SELECT project_id,run_id FROM staged_writes WHERE command_id=?1",
                        [command_id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let Some((persisted_project, persisted_run)) = persisted_scope else {
                    return Err(StoreError::StagedWriteNotFound);
                };
                if parse_id::<ProjectId>(&persisted_project)? != operation.project()
                    || parse_id::<RunId>(&persisted_run)? != intent.run
                {
                    return Err(StoreError::InvalidOperationPermit);
                }
            }
            let state: Option<String> = transaction
                .query_row(
                    "SELECT state FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            match state.as_deref() {
                Some("settled") => {
                    let record = load_staged_write_record(&transaction, command_id)?;
                    transaction.commit()?;
                    return Ok(record);
                }
                Some("pending") => {}
                Some(_) => return Err(StoreError::MalformedRecord),
                None => return Err(StoreError::StagedWriteNotFound),
            }
            Self::validate_staged_write_install_owner(
                &transaction,
                &intent,
                fence,
                use_recorded_owner,
            )?;
            let StagedWriteInstallOutcome {
                status,
                observed_hash,
                conflict_reason,
            } = Self::dispatch_pending_staged_write(
                &transaction,
                &root,
                command_id,
                &intent,
                fence,
            )?;
            #[cfg(test)]
            if intent.source_seat.is_some() {
                staged_write_install_pause::wait_settlement(intent.project, intent.run);
            }
            let record = Self::settle_staged_write(
                &transaction,
                &intent,
                fence,
                status,
                observed_hash,
                conflict_reason,
                use_recorded_owner,
            )?;
            transaction.commit()?;
            Ok(record)
        })
    }

    fn validate_staged_write_install_owner(
        transaction: &Transaction<'_>,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
        use_recorded_owner: bool,
    ) -> Result<(), StoreError> {
        if use_recorded_owner {
            if fence != intent.owner_fence {
                return Err(StoreError::WrongOwner);
            }
            ensure_no_project_human_control(transaction, intent.project, Timestamp::now())
        } else {
            validate_fence(transaction, fence)?;
            validate_run_owner(transaction, intent.run, intent.project, fence)
        }
    }

    fn dispatch_pending_staged_write(
        transaction: &Transaction<'_>,
        root: &Path,
        command_id: CommandId,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
    ) -> Result<StagedWriteInstallOutcome, StoreError> {
        if root.to_string_lossy() != intent.root_identity {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::Conflict,
                observed_hash: None,
                conflict_reason: Some(FileWriteConflictReason::ProjectRootChanged),
            });
        }
        let target = checked_target_path(root, &intent.path, false)?;
        let target_hash = hash_file_if_present(&target)?;
        if let Some(seat) = intent.source_seat {
            let expected_hash = intent
                .expected_hash
                .as_ref()
                .ok_or(StoreError::MalformedRecord)?;
            match portable_source_write::validate_expected_source(
                transaction,
                intent.project,
                seat,
                &intent.path,
                expected_hash,
            ) {
                Ok(()) => {}
                Err(StoreError::SourceRevisionChanged) => {
                    return Ok(StagedWriteInstallOutcome {
                        status: FileWriteStatus::Conflict,
                        observed_hash: target_hash,
                        conflict_reason: Some(FileWriteConflictReason::SourceRevisionChanged),
                    });
                }
                Err(error) => return Err(error),
            }
        }
        if target_hash.as_ref() == Some(&intent.new_hash) {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::Installed,
                observed_hash: target_hash,
                conflict_reason: None,
            });
        }

        let context = load_run_context(transaction, intent.run)?;
        validate_unblocked_pending_obligation(transaction, context.task, fence.seat)?;

        let stage_directory = stage_directory(root, true)?;
        let stage = stage_path(root, command_id);
        let target = checked_target_path(root, &intent.path, true)?;
        let stage_bytes = match fs::read(&stage) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StagedWriteInstallOutcome {
                    status: FileWriteStatus::MissingStage,
                    observed_hash: target_hash,
                    conflict_reason: None,
                });
            }
            Err(error) => return Err(error.into()),
        };
        if ContentHash::sha256(&stage_bytes) != intent.new_hash {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::CorruptStage,
                observed_hash: target_hash,
                conflict_reason: None,
            });
        }
        if target_hash != intent.expected_hash {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::Conflict,
                observed_hash: target_hash,
                conflict_reason: Some(FileWriteConflictReason::TargetChanged),
            });
        }
        if let Some(expected) = &intent.expected_hash
            && !preserve_original(root, command_id, &target, expected)?
        {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::Conflict,
                observed_hash: hash_file_if_present(&target)?,
                conflict_reason: Some(FileWriteConflictReason::TargetChanged),
            });
        }
        fs::rename(&stage, &target)?;
        File::open(stage_directory)?.sync_all()?;
        if let Some(parent) = target.parent() {
            File::open(parent)?.sync_all()?;
        }
        let observed_hash = hash_file_if_present(&target)?;
        if observed_hash.as_ref() != Some(&intent.new_hash) {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::Conflict,
                observed_hash,
                conflict_reason: Some(FileWriteConflictReason::PostInstallHashMismatch),
            });
        }
        Ok(StagedWriteInstallOutcome {
            status: FileWriteStatus::Installed,
            observed_hash,
            conflict_reason: None,
        })
    }

    /// Reconciles all writes for the project and returns their command/path-correlated outcomes.
    /// The recovery reference must belong to the active project recovery lease and is counted for
    /// the complete scan and install loop.
    ///
    /// # Errors
    ///
    /// Returns a typed store error for invalid roots, stale fences, malformed staged records, or
    /// filesystem/database failures.
    pub fn reconcile_staged_writes(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        fence: OwnerFence,
        recovery: &RecoveryRef,
    ) -> Result<Vec<StagedWriteRecord>, StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        let commands = self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT command_id FROM staged_writes WHERE project_id=?1 AND recovery_batch_id IS NULL ORDER BY rowid",
            )?;
            let rows = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?;
            rows.map(|row| parse_id::<CommandId>(&row?))
                .collect::<Result<Vec<_>, StoreError>>()
        })?;
        commands
            .into_iter()
            .map(|command| {
                self.install_staged_write_internal(
                    project_root.as_ref(),
                    command,
                    fence,
                    false,
                    None,
                )
            })
            .collect()
    }

    /// Reconciles only existing pending intents for a project using each run's immutable owner.
    ///
    /// This startup-recovery path does not authorize new writes and is safe after ownership
    /// takeover because the durable intent was committed before the filesystem install.
    /// The recovery reference remains counted across collection and every install attempt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for invalid or excessive pending writes,
    /// [`StoreError::HumanControlActive`] while a project human-control lease is live, or a typed
    /// root, filesystem, staged-record, or database error.
    pub fn reconcile_staged_writes_for_project(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        max_records: usize,
        recovery: &RecoveryRef,
    ) -> Result<Vec<StagedWriteRecord>, StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let commands = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            let mut statement = transaction.prepare(
                "SELECT command_id FROM staged_writes WHERE project_id=?1 AND state='pending' AND recovery_batch_id IS NULL ORDER BY rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![project.to_string(), i64::try_from(max_records + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?],
                |row| row.get::<_, String>(0),
            )?;
            let mut commands = Vec::new();
            for row in rows {
                if commands.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                commands.push(parse_id::<CommandId>(&row?)?);
            }
            drop(statement);
            transaction.commit()?;
            Ok(commands)
        })?;
        let mut reconciled = Vec::with_capacity(commands.len());
        for command in commands {
            let intent = self.staged_write_intent(command)?;
            if intent.project != project {
                return Err(StoreError::ProjectNotFound);
            }
            match self.install_staged_write_internal(&root, command, intent.owner_fence, true, None)
            {
                Ok(record) => reconciled.push(record),
                Err(StoreError::WorkBlocked | StoreError::WrongOwner) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(reconciled)
    }

    fn staged_write_intent(&self, command_id: CommandId) -> Result<StagedWriteIntent, StoreError> {
        self.with_connection(|connection| {
            let row: Option<StagedWriteIntentRow> = connection
                .query_row(
            "SELECT project_id,root_identity,run_id,path,expected_hash,new_hash,state,status,observed_hash,conflict_reason,undo_unavailable_round_id,source_entity_kind,source_entity_id FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
                            row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?,
                            row.get(11)?, row.get(12)?,
                        ))
                    },
                )
                .optional()?;
            let Some((project, root_identity, run, path, expected, new, state, status, observed, reason, undo_unavailable_round_id, source_kind, source_id)) = row else {
                return Err(StoreError::StagedWriteNotFound);
            };
            let source_seat = match (source_kind.as_deref(), source_id.as_deref()) {
                (None, None) => None,
                (Some("seat"), Some(id)) => Some(parse_id::<SeatId>(id)?),
                _ => return Err(StoreError::MalformedRecord),
            };
            let context_json: String = connection.query_row(
                "SELECT context_json FROM runs WHERE id=?1",
                [&run],
                |row| row.get(0),
            )?;
            let context: RunContext = serde_json::from_str(&context_json)?;
            let path = ProjectRelativePath::new(path)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let new_hash = ContentHash::new(new)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let settled = if state == "settled" {
                Some(staged_write_record(
                    command_id,
                    path.clone(),
                    parse_file_write_status(status.as_deref().ok_or(StoreError::MalformedRecord)?)?,
                    new_hash.clone(),
                    observed
                        .map(ContentHash::new)
                        .transpose()
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    reason
                        .as_deref()
                        .map(parse_file_write_conflict_reason)
                        .transpose()?,
                ))
            } else if state == "pending" {
                None
            } else {
                return Err(StoreError::MalformedRecord);
            };
            Ok(StagedWriteIntent {
                command_id,
                project: parse_id(&project)?,
                root_identity,
                run: parse_id(&run)?,
                path,
                expected_hash: expected
                    .map(ContentHash::new)
                    .transpose()
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                new_hash,
                scope: context.scope,
                owner_fence: context.owner,
                undo_unavailable_round_id,
                source_seat,
                settled,
            })
        })
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Settlement atomically validates and records the file result with its source-revision CAS."
    )]
    fn settle_staged_write(
        transaction: &Transaction<'_>,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
        status: FileWriteStatus,
        observed_hash: Option<ContentHash>,
        conflict_reason: Option<FileWriteConflictReason>,
        use_recorded_owner: bool,
    ) -> Result<StagedWriteRecord, StoreError> {
        if (status == FileWriteStatus::Conflict) != conflict_reason.is_some()
            || (status == FileWriteStatus::Installed
                && observed_hash.as_ref() != Some(&intent.new_hash))
            || (status != FileWriteStatus::Installed
                && status != FileWriteStatus::Conflict
                && conflict_reason.is_some())
        {
            return Err(StoreError::MalformedRecord);
        }
        let state: Option<String> = transaction
            .query_row(
                "SELECT state FROM staged_writes WHERE command_id=?1",
                [intent.command_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(StoreError::StagedWriteNotFound);
        };
        if state == "settled" {
            return load_staged_write_record(transaction, intent.command_id);
        }
        if use_recorded_owner {
            if fence != intent.owner_fence {
                return Err(StoreError::WrongOwner);
            }
            ensure_no_project_human_control(transaction, intent.project, Timestamp::now())?;
        } else {
            validate_fence(transaction, fence)?;
        }
        let (status, conflict_reason) = if status == FileWriteStatus::Installed {
            if let Some(seat) = intent.source_seat {
                let expected_hash = intent
                    .expected_hash
                    .as_ref()
                    .ok_or(StoreError::MalformedRecord)?;
                if portable_source_write::settle_source_revision(
                    transaction,
                    intent.project,
                    seat,
                    &intent.path,
                    expected_hash,
                    &intent.new_hash,
                )? {
                    (status, conflict_reason)
                } else {
                    (
                        FileWriteStatus::Conflict,
                        Some(FileWriteConflictReason::SourceRevisionChanged),
                    )
                }
            } else {
                (status, conflict_reason)
            }
        } else {
            (status, conflict_reason)
        };
        let record = staged_write_record(
            intent.command_id,
            intent.path.clone(),
            status,
            intent.new_hash.clone(),
            observed_hash.clone(),
            conflict_reason,
        );
        transaction.execute(
            "UPDATE staged_writes
                SET state='settled',status=?2,observed_hash=?3,conflict_reason=?4,
                    undo_unavailable_round_id=NULL
              WHERE command_id=?1 AND state='pending'",
            params![
                intent.command_id.to_string(),
                file_write_status_text(status),
                observed_hash.as_ref().map(ContentHash::as_str),
                conflict_reason.map(file_write_conflict_reason_text),
            ],
        )?;
        if status == FileWriteStatus::Installed
            && let Some(round_id) = intent.undo_unavailable_round_id
        {
            let updated = transaction.execute(
                "UPDATE project_mutation_rounds SET state='unavailable'
                  WHERE id=?1 AND project_id=?2 AND run_id=?3",
                params![round_id, intent.project.to_string(), intent.run.to_string()],
            )?;
            if updated != 1 {
                return Err(StoreError::MalformedRecord);
            }
            transaction.execute(
                "DELETE FROM project_mutation_snapshots WHERE round_id=?1",
                [round_id],
            )?;
        }
        append_event(
            transaction,
            &intent.scope,
            AggregateId::Run(intent.run),
            2,
            intent.command_id,
            Actor::Seat(fence.seat),
            DomainEvent::FileWriteSettled {
                command: intent.command_id,
                project: intent.project,
                run: intent.run,
                path: intent.path.clone(),
                new_hash: intent.new_hash.clone(),
                status,
                observed_hash,
                conflict_reason,
            },
        )?;
        Ok(record)
    }
}

#[cfg(test)]
mod staged_write_install_pause {
    use super::{ProjectId, RunId};
    use std::sync::{Mutex, mpsc};

    #[derive(Clone, Copy)]
    enum Point {
        Install,
        Settlement,
    }

    struct Pause {
        project: ProjectId,
        run: RunId,
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
    }

    static INSTALL_PAUSE: Mutex<Option<Pause>> = Mutex::new(None);
    static SETTLEMENT_PAUSE: Mutex<Option<Pause>> = Mutex::new(None);

    fn slot(point: Point) -> &'static Mutex<Option<Pause>> {
        match point {
            Point::Install => &INSTALL_PAUSE,
            Point::Settlement => &SETTLEMENT_PAUSE,
        }
    }

    pub(super) struct Reset(ProjectId, RunId, Point);

    impl Drop for Reset {
        fn drop(&mut self) {
            if let Ok(mut pause) = slot(self.2).lock()
                && pause
                    .as_ref()
                    .is_some_and(|pause| pause.project == self.0 && pause.run == self.1)
            {
                *pause = None;
            }
        }
    }

    pub(super) fn arm(
        project: ProjectId,
        run: RunId,
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
    ) -> Reset {
        arm_at(Point::Install, project, run, entered, resume)
    }

    pub(super) fn arm_settlement(
        project: ProjectId,
        run: RunId,
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
    ) -> Reset {
        arm_at(Point::Settlement, project, run, entered, resume)
    }

    fn arm_at(
        point: Point,
        project: ProjectId,
        run: RunId,
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
    ) -> Reset {
        *slot(point).lock().expect("pause hook lock") = Some(Pause {
            project,
            run,
            entered,
            resume,
        });
        Reset(project, run, point)
    }

    pub(super) fn wait(project: ProjectId, run: RunId) {
        wait_at(Point::Install, project, run);
    }

    pub(super) fn wait_settlement(project: ProjectId, run: RunId) {
        wait_at(Point::Settlement, project, run);
    }

    fn wait_at(point: Point, project: ProjectId, run: RunId) {
        let pause = {
            let mut pause_slot = slot(point).lock().expect("pause hook lock");
            if pause_slot
                .as_ref()
                .is_some_and(|pause| pause.project == project && pause.run == run)
            {
                pause_slot.take()
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            let _ = pause.entered.send(());
            let _ = pause.resume.recv();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::staged_write_install_pause;
    use super::*;
    use crate::RecoveryStart;
    use hull_core::{
        CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath, QueueItemId,
        RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
    };
    use std::sync::mpsc;
    use std::time::Duration;

    struct PreparedInstall {
        _directory: tempfile::TempDir,
        store: Store,
        root: std::path::PathBuf,
        project: ProjectId,
        run: RunId,
        fence: OwnerFence,
        permit: super::super::recovery_gate::ProjectOperationPermit,
        operation: ProjectOperationRef,
        command: CommandId,
    }

    fn prepared_install() -> PreparedInstall {
        let directory = tempfile::tempdir().expect("temporary directory");
        let database = directory.path().join("store.sqlite3");
        let root = directory.path().join("project");
        std::fs::create_dir_all(&root).expect("project root");
        let store = Store::open(database).expect("store opens");
        let project = ProjectId::new();
        store
            .create_project(CommandId::new(), project, "Paused installer")
            .expect("project is created");
        let seat = SeatId::new();
        store
            .create_seat(CommandId::new(), project, seat, "Installer", "Worker")
            .expect("seat is created");
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Install a staged file",
                QueueItemId::new(),
                seat,
            )
            .expect("task is created");
        let permit = store
            .begin_project_operation(project)
            .expect("operation is admitted");
        let operation = permit.as_ref();
        let fence: OwnerFence = store
            .acquire_owner(
                seat,
                "paused-installer",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
                &operation,
            )
            .expect("owner is acquired")
            .fence;
        let run = RunId::new();
        let context = RunContext::new(
            run,
            task,
            Scope::new(project, None, None).expect("project scope"),
            fence,
            vec![SourceRevision::new(
                ProjectRelativePath::new("instructions.md").expect("source path"),
                ContentHash::sha256(b"instructions"),
            )],
        );
        store
            .begin_run(CommandId::new(), context, &operation)
            .expect("run is recorded");
        let command = CommandId::new();
        store
            .prepare_staged_write(
                command,
                &root,
                project,
                run,
                ProjectRelativePath::new("result.txt").expect("target path"),
                None,
                b"staged bytes",
                fence,
                &operation,
            )
            .expect("intent and stage file are created");

        PreparedInstall {
            _directory: directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            command,
        }
    }

    fn patch_backup_id(store: &Store, command: CommandId) -> CommandId {
        store
            .with_connection(|connection| {
                let backup_id: String = connection.query_row(
                    "SELECT backup_id FROM patch_batch_backup_ownership WHERE command_id=?1",
                    [command.to_string()],
                    |row| row.get(0),
                )?;
                parse_id(&backup_id)
            })
            .expect("patch backup ownership exists")
    }

    #[cfg(unix)]
    #[test]
    fn recovery_temp_is_private_when_created_and_preserves_colliding_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let directory = tempfile::tempdir().expect("temporary directory");
        let project = directory.path().join("project");
        std::fs::create_dir(&project).expect("project directory");
        let (temporary, file) = create_recovery_temp(&project, CommandId::new())
            .expect("private recovery temp is created");
        assert_eq!(
            file.metadata().expect("temp metadata").permissions().mode() & 0o777,
            0o600
        );
        drop(file);
        std::fs::remove_file(temporary).expect("remove recovery temp");

        let existing = project.join("keep-me");
        std::fs::write(&existing, b"unrelated contents").expect("existing file");
        let id = CommandId::new();
        let collision = project.join(format!(".hull-recover-{id}.tmp"));
        symlink(&existing, &collision).expect("pre-existing symlink");

        assert!(create_recovery_temp(&project, id).is_err());
        assert!(
            std::fs::symlink_metadata(&collision)
                .expect("colliding symlink remains")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(existing).expect("unrelated file remains"),
            b"unrelated contents"
        );

        let command = CommandId::new();
        stage_directory(directory.path(), true).expect("backup directory");
        let backup = backup_path(directory.path(), command);
        std::fs::write(&backup, b"private before image").expect("backup file");
        std::fs::set_permissions(&backup, fs::Permissions::from_mode(0o640)).expect("backup mode");
        let target = project.join("restored.txt");
        let expected_hash = ContentHash::sha256(b"private before image");
        assert!(
            restore_patch_backup_with_temp_id(
                directory.path(),
                command,
                &target,
                &expected_hash,
                id,
            )
            .is_err()
        );
        assert!(
            std::fs::symlink_metadata(&collision)
                .expect("restore leaves the colliding symlink untouched")
                .file_type()
                .is_symlink()
        );
        restore_patch_backup(directory.path(), command, &target, &expected_hash)
            .expect("backup is restored");
        assert_eq!(
            std::fs::read(&target).expect("restored contents"),
            b"private before image"
        );
        assert_eq!(
            std::fs::metadata(target)
                .expect("restored metadata")
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn patch_before_images_are_private_and_old_staging_directories_are_tightened() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let target_dir = root.join("project");
        std::fs::create_dir(&target_dir).expect("project directory");
        let target = target_dir.join("private.txt");
        std::fs::write(&target, b"private before image").expect("source file");
        std::fs::set_permissions(&target, fs::Permissions::from_mode(0o600))
            .expect("private source mode");

        let staging = stage_directory(root, true).expect("private staging directory");
        let initial_backup = staging.join("initial-mode-check");
        let file = create_private_file(&initial_backup).expect("private file opens");
        assert_eq!(
            file.metadata().expect("metadata").permissions().mode() & 0o777,
            0o600
        );
        drop(file);
        std::fs::remove_file(initial_backup).expect("remove mode-check file");

        let command = CommandId::new();
        let expected = ContentHash::sha256(b"private before image");
        assert!(preserve_original(root, command, &target, &expected).expect("backup copied"));
        let backup = backup_path(root, command);
        assert_eq!(
            std::fs::read(&backup).expect("backup bytes"),
            b"private before image"
        );
        assert_eq!(
            std::fs::metadata(&backup)
                .expect("backup metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let hull = root.join(".hull");
        std::fs::set_permissions(&hull, fs::Permissions::from_mode(0o755))
            .expect("simulate old hull directory mode");
        std::fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))
            .expect("simulate old staging directory mode");
        std::fs::set_permissions(&backup, fs::Permissions::from_mode(0o644))
            .expect("simulate a crash leftover backup");
        assert!(preserve_original(root, command, &target, &expected).expect("leftover validated"));
        for path in [&hull, &staging] {
            assert_eq!(
                std::fs::metadata(path)
                    .expect("directory metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        let collision_command = CommandId::new();
        let collision = backup_path(root, collision_command);
        let unrelated = root.join("unrelated");
        std::fs::write(&unrelated, b"do not delete").expect("unrelated file");
        symlink(&unrelated, &collision).expect("backup symlink collision");
        assert!(preserve_original(root, collision_command, &target, &expected).is_err());
        assert!(
            std::fs::symlink_metadata(&collision)
                .expect("collision remains")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(unrelated).expect("unrelated content remains"),
            b"do not delete"
        );
    }

    #[test]
    fn abandoned_install_worker_keeps_recovery_closed_until_the_store_call_returns() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            command,
            ..
        } = prepared_install();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let _reset = staged_write_install_pause::arm(project, run, entered_tx, resume_rx);
        let store_for_worker = store.clone();
        let root_for_worker = root.clone();
        let worker_operation = operation.clone();
        let (finished_tx, finished_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = store_for_worker
                .install_staged_write(&root_for_worker, command, fence, &worker_operation)
                .map(|_| ())
                .map_err(|error| error.to_string());
            let _ = finished_tx.send(result);
        });

        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("installer reaches the pause after acquiring its counted use");
        drop(permit);
        assert!(matches!(
            store.begin_project_recovery(project),
            Err(StoreError::RecoveryBlocked)
        ));

        // Dropping the thread handle models a cancelled caller. The synchronous Store call still
        // owns its counted use, so recovery cannot mistake the detached worker for quiescent.
        drop(worker);
        resume_tx.send(()).expect("release installer");
        finished_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("installer returns and drops its counted use")
            .expect("install completes using its admitted use");
        assert_eq!(
            std::fs::read(root.join("result.txt")).expect("installed file"),
            b"staged bytes"
        );

        let recovery = store
            .begin_project_recovery(project)
            .expect("recovery may retry after the worker returns");
        let RecoveryStart::Lease(recovery) = recovery else {
            panic!("abandoned operation must leave admission closed for recovery");
        };
        drop(recovery);
        assert!(matches!(
            store.install_staged_write(&root, command, fence, &operation),
            Err(StoreError::InvalidOperationPermit)
        ));
    }

    #[test]
    fn patch_batch_recovery_cleans_payload_temp_when_target_was_not_installed() {
        let PreparedInstall {
            _directory: directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("result.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path,
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("batch journal and before image are durable");

        let stage_temp = patch_stage_temp_path(&target, command);
        let unrelated_temp = target.parent().unwrap().join(".hull-apply-user-file.tmp");
        std::fs::write(&stage_temp, b"partial staged payload")
            .expect("simulate interrupted staging before installation");
        std::fs::write(&unrelated_temp, b"unrelated user file").expect("unrelated sibling file");
        drop(operation);
        drop(permit);
        let database = directory.path().join("store.sqlite3");
        drop(store);
        let store = Store::open(database).expect("store reopens after the simulated restart");

        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("recovery lease starts")
        else {
            panic!("pending batch requires recovery");
        };
        assert_eq!(
            store
                .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
                .expect("staging-only crash is safely retired"),
            1
        );
        assert_eq!(
            std::fs::read(&target).expect("before image remains"),
            b"before"
        );
        assert!(
            !stage_temp.exists(),
            "orphaned journaled payload is cleaned"
        );
        assert_eq!(
            std::fs::read(unrelated_temp).expect("unrelated file survives"),
            b"unrelated user file"
        );
    }

    #[test]
    fn abandoned_operation_cannot_create_patch_backup_or_journal() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("existing.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        let command = CommandId::new();
        let batch = CommandId::new();
        let stale_operation = operation.clone();
        drop((operation, permit));

        assert!(matches!(
            store.prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path,
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &stale_operation,
            ),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(
            !backup_path(&root, command).exists(),
            "rejected operation does not create a backup"
        );
        let journaled: bool = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM staged_writes WHERE recovery_batch_id=?1)",
                    [batch.to_string()],
                    |row| row.get(0),
                )?)
            })
            .expect("journal state is readable");
        assert!(
            !journaled,
            "rejected operation does not create recovery rows"
        );
    }

    #[test]
    fn stale_owner_cannot_clean_patch_payload_before_completion_is_rejected() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit: _permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("result.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        store
            .capture_project_mutation_before(&root, project, run, fence.seat, 1, &path, fence)
            .expect("before image is recorded");

        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path: path.clone(),
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("batch journal is durable");

        let stage_temp = patch_stage_temp_path(&target, command);
        std::fs::write(&stage_temp, b"active staged payload").expect("payload temp");
        std::fs::write(&target, b"after").expect("simulate installed target");
        let after_images = [ProjectMutationAfterImage {
            path,
            after_hash: Some(ContentHash::sha256(b"after")),
        }];
        let stale_fence = OwnerFence::new(SeatId::new(), fence.generation);

        assert!(
            store
                .complete_project_patch_batch(
                    batch,
                    &root,
                    project,
                    run,
                    fence.seat,
                    1,
                    &after_images,
                    stale_fence,
                    &operation,
                )
                .is_err()
        );
        assert_eq!(
            std::fs::read(&stage_temp).expect("stale caller preserves payload"),
            b"active staged payload"
        );

        store
            .complete_project_patch_batch(
                batch,
                &root,
                project,
                run,
                fence.seat,
                1,
                &after_images,
                fence,
                &operation,
            )
            .expect("current owner completes and cleans the payload");
        assert!(!stage_temp.exists());
    }

    #[test]
    fn stale_owner_cannot_retire_patch_batch_or_clean_its_payload() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit: _permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("result.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        store
            .capture_project_mutation_before(&root, project, run, fence.seat, 1, &path, fence)
            .expect("before image is recorded");

        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path,
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("batch journal is durable");

        let stage_temp = patch_stage_temp_path(&target, command);
        std::fs::write(&stage_temp, b"active staged payload").expect("payload temp");
        let stale_fence = OwnerFence::new(SeatId::new(), fence.generation);
        assert!(
            store
                .retire_project_patch_batch(batch, &root, project, run, stale_fence, &operation)
                .is_err()
        );
        assert_eq!(
            std::fs::read(&stage_temp).expect("stale owner preserves payload"),
            b"active staged payload"
        );

        store
            .retire_project_patch_batch(batch, &root, project, run, fence, &operation)
            .expect("current owner retires the batch");
        assert!(!stage_temp.exists());
    }

    #[test]
    fn patch_batch_recovery_restores_an_installed_target_after_restart_boundary() {
        let PreparedInstall {
            _directory: directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("result.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        let before_hash = ContentHash::sha256(b"before");
        let after_hash = ContentHash::sha256(b"after");
        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path,
                    before_hash: Some(before_hash),
                    after_hash: Some(after_hash),
                }],
                fence,
                &operation,
            )
            .expect("batch journal and before image are durable");
        std::fs::write(&target, b"after").expect("simulate installed patch");
        let stage_temp = patch_stage_temp_path(&target, command);
        let unrelated_temp = target.parent().unwrap().join(".hull-apply-user-file.tmp");
        std::fs::write(&stage_temp, b"staged after payload").expect("simulate interrupted staging");
        std::fs::write(&unrelated_temp, b"unrelated user file").expect("unrelated sibling file");
        drop(operation);
        drop(permit);
        let database = directory.path().join("store.sqlite3");
        drop(store);
        let store = Store::open(database).expect("store reopens after the simulated restart");

        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("recovery lease starts")
        else {
            panic!("pending batch requires recovery");
        };
        std::fs::write(&target, b"third state").expect("simulate an unrecorded external edit");
        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(&target).expect("third state remains untouched"),
            b"third state"
        );
        assert_eq!(
            std::fs::read(&stage_temp).expect("unsafe recovery preserves payload"),
            b"staged after payload"
        );
        assert_eq!(
            std::fs::read(&unrelated_temp).expect("unrelated file remains"),
            b"unrelated user file"
        );
        std::fs::write(&target, b"after").expect("restore recorded after state for retry");
        assert_eq!(
            store
                .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
                .expect("installed target is rolled back"),
            1
        );
        assert_eq!(std::fs::read(&target).expect("restored target"), b"before");
        assert!(
            !stage_temp.exists(),
            "recovery removes the journaled payload temp"
        );
        assert_eq!(
            std::fs::read(unrelated_temp).expect("unrelated file survives"),
            b"unrelated user file"
        );
    }

    #[test]
    fn patch_batch_recovery_rolls_back_replacements_and_new_files_together() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let already_restored = root.join("already-restored.txt");
        let replaced = root.join("existing.txt");
        let created = root.join("new.txt");
        std::fs::write(&already_restored, b"restored bytes").expect("before image");
        std::fs::write(&replaced, b"old bytes").expect("before image");
        let batch = CommandId::new();
        let restored_command = CommandId::new();
        let replacement = CommandId::new();
        let creation = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[
                    PatchRecoveryWrite {
                        command_id: restored_command,
                        path: ProjectRelativePath::new("already-restored.txt")
                            .expect("already-restored path"),
                        before_hash: Some(ContentHash::sha256(b"restored bytes")),
                        after_hash: Some(ContentHash::sha256(b"initially installed bytes")),
                    },
                    PatchRecoveryWrite {
                        command_id: replacement,
                        path: ProjectRelativePath::new("existing.txt").expect("existing path"),
                        before_hash: Some(ContentHash::sha256(b"old bytes")),
                        after_hash: Some(ContentHash::sha256(b"new bytes")),
                    },
                    PatchRecoveryWrite {
                        command_id: creation,
                        path: ProjectRelativePath::new("new.txt").expect("new path"),
                        before_hash: None,
                        after_hash: Some(ContentHash::sha256(b"created bytes")),
                    },
                ],
                fence,
                &operation,
            )
            .expect("all before-images are journaled");
        std::fs::write(&already_restored, b"initially installed bytes")
            .expect("simulate first target installation");
        std::fs::write(&already_restored, b"restored bytes")
            .expect("simulate first rollback before restart");
        // Model a restart after the first target has already been rolled back.
        std::fs::write(&replaced, b"new bytes").expect("simulate replacement install");
        std::fs::write(&created, b"created bytes").expect("simulate new-file install");
        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batch requires recovery");
        };

        assert_eq!(
            store
                .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
                .expect("all files in the batch are rolled back"),
            1
        );
        assert_eq!(
            std::fs::read(&already_restored).expect("previously restored file remains"),
            b"restored bytes"
        );
        assert_eq!(
            std::fs::read(&replaced).expect("replacement restored"),
            b"old bytes"
        );
        assert!(!created.exists(), "new file is removed by rollback");
    }

    #[test]
    fn incomplete_patch_batch_fails_closed_before_restoring_any_target() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let first_target = root.join("first.txt");
        let second_target = root.join("second.txt");
        std::fs::write(&first_target, b"first before").expect("first before-image");
        std::fs::write(&second_target, b"second before").expect("second before-image");
        let first_command = CommandId::new();
        let second_command = CommandId::new();
        store
            .prepare_project_patch_batch(
                CommandId::new(),
                &root,
                project,
                run,
                1,
                &[
                    PatchRecoveryWrite {
                        command_id: first_command,
                        path: ProjectRelativePath::new("first.txt").expect("first path"),
                        before_hash: Some(ContentHash::sha256(b"first before")),
                        after_hash: Some(ContentHash::sha256(b"first after")),
                    },
                    PatchRecoveryWrite {
                        command_id: second_command,
                        path: ProjectRelativePath::new("second.txt").expect("second path"),
                        before_hash: Some(ContentHash::sha256(b"second before")),
                        after_hash: Some(ContentHash::sha256(b"second after")),
                    },
                ],
                fence,
                &operation,
            )
            .expect("both writes are journaled");
        std::fs::write(&first_target, b"first after").expect("simulate first install");
        std::fs::write(&second_target, b"second after").expect("simulate second install");
        store
            .with_connection(|connection| {
                connection.execute(
                    "DELETE FROM staged_writes WHERE command_id=?1",
                    [second_command.to_string()],
                )?;
                Ok(())
            })
            .expect("simulate an incomplete durable batch");
        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batch requires recovery");
        };

        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::MalformedRecord)
        ));
        assert_eq!(
            std::fs::read(&first_target).expect("first target remains installed"),
            b"first after"
        );
        assert_eq!(
            std::fs::read(&second_target).expect("second target remains installed"),
            b"second after"
        );
    }

    #[test]
    fn missing_patch_backup_fails_closed_before_restoring_any_target() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let first_target = root.join("first.txt");
        let second_target = root.join("second.txt");
        std::fs::write(&first_target, b"first before").expect("first before-image");
        std::fs::write(&second_target, b"second before").expect("second before-image");
        let first_command = CommandId::new();
        let second_command = CommandId::new();
        store
            .prepare_project_patch_batch(
                CommandId::new(),
                &root,
                project,
                run,
                1,
                &[
                    PatchRecoveryWrite {
                        command_id: first_command,
                        path: ProjectRelativePath::new("first.txt").expect("first path"),
                        before_hash: Some(ContentHash::sha256(b"first before")),
                        after_hash: Some(ContentHash::sha256(b"first after")),
                    },
                    PatchRecoveryWrite {
                        command_id: second_command,
                        path: ProjectRelativePath::new("second.txt").expect("second path"),
                        before_hash: Some(ContentHash::sha256(b"second before")),
                        after_hash: Some(ContentHash::sha256(b"second after")),
                    },
                ],
                fence,
                &operation,
            )
            .expect("both backups are journaled");
        std::fs::write(&first_target, b"first after").expect("simulate first install");
        std::fs::write(&second_target, b"second after").expect("simulate second install");
        let backup_id = patch_backup_id(&store, second_command);
        std::fs::remove_file(backup_path(&root, backup_id)).expect("remove one backup");
        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batch requires recovery");
        };

        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(&first_target).expect("first target remains installed"),
            b"first after"
        );
        assert_eq!(
            std::fs::read(&second_target).expect("second target remains installed"),
            b"second after"
        );
    }

    #[test]
    fn unmatched_pending_patch_snapshot_blocks_all_batch_restoration() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let target = root.join("matched.txt");
        let orphan = root.join("orphan.txt");
        std::fs::write(&target, b"before image").expect("target before-image");
        std::fs::write(&orphan, b"orphan before-image").expect("orphan before-image");
        let path = ProjectRelativePath::new("matched.txt").expect("matched path");
        let orphan_path = ProjectRelativePath::new("orphan.txt").expect("orphan path");
        let command = CommandId::new();
        store
            .prepare_project_patch_batch(
                CommandId::new(),
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path: path.clone(),
                    before_hash: Some(ContentHash::sha256(b"before image")),
                    after_hash: Some(ContentHash::sha256(b"after image")),
                }],
                fence,
                &operation,
            )
            .expect("batch is prepared");
        store
            .capture_project_mutation_before(&root, project, run, fence.seat, 1, &path, fence)
            .expect("matching before-image is captured");
        store
            .capture_project_mutation_before(
                &root,
                project,
                run,
                fence.seat,
                2,
                &orphan_path,
                fence,
            )
            .expect("unmatched pending before-image is captured");
        std::fs::write(&target, b"after image").expect("simulate installed patch");
        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batch requires recovery");
        };

        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(&target).expect("unmatched snapshot blocks restoration"),
            b"after image"
        );
    }

    #[test]
    fn pending_patch_batches_are_globally_preflighted_before_any_restore() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let first_target = root.join("first.txt");
        let second_target = root.join("second.txt");
        std::fs::write(&first_target, b"first before").expect("first before-image");
        std::fs::write(&second_target, b"second before").expect("second before-image");
        let first_command = CommandId::new();
        let second_command = CommandId::new();
        let batch_a = CommandId::new();
        let batch_b = CommandId::new();
        let (first_batch, second_batch) = if batch_a.to_string() < batch_b.to_string() {
            (batch_a, batch_b)
        } else {
            (batch_b, batch_a)
        };
        store
            .prepare_project_patch_batch(
                first_batch,
                &root,
                project,
                run,
                1,
                &[
                    PatchRecoveryWrite {
                        command_id: first_command,
                        path: ProjectRelativePath::new("first.txt").expect("first path"),
                        before_hash: Some(ContentHash::sha256(b"first before")),
                        after_hash: Some(ContentHash::sha256(b"first after")),
                    },
                    PatchRecoveryWrite {
                        command_id: second_command,
                        path: ProjectRelativePath::new("second.txt").expect("second path"),
                        before_hash: Some(ContentHash::sha256(b"second before")),
                        after_hash: Some(ContentHash::sha256(b"second after")),
                    },
                ],
                fence,
                &operation,
            )
            .expect("both writes are journaled");
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE staged_writes SET recovery_batch_id=?1,recovery_batch_size=1
                     WHERE command_id=?2",
                    params![second_batch.to_string(), second_command.to_string()],
                )?;
                connection.execute(
                    "UPDATE patch_batch_backup_ownership SET batch_id=?1 WHERE command_id=?2",
                    params![second_batch.to_string(), second_command.to_string()],
                )?;
                connection.execute(
                    "UPDATE staged_writes SET recovery_batch_size=1 WHERE command_id=?1",
                    [first_command.to_string()],
                )?;
                Ok(())
            })
            .expect("model two pending batches in the recovery journal");
        std::fs::write(&first_target, b"first after").expect("simulate first install");
        std::fs::write(&second_target, b"second after").expect("simulate second install");
        let backup_id = patch_backup_id(&store, second_command);
        std::fs::remove_file(backup_path(&root, backup_id)).expect("remove later backup");
        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batches require recovery");
        };

        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(&first_target).expect("first target remains installed"),
            b"first after"
        );
        assert_eq!(
            std::fs::read(&second_target).expect("second target remains installed"),
            b"second after"
        );
    }

    #[test]
    fn orphaned_backup_ownership_is_preflighted_before_any_batch_restore() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let target = root.join("pending.txt");
        let orphan_target = root.join("interrupted.txt");
        std::fs::write(&target, b"before").expect("pending target before-image");
        std::fs::write(&orphan_target, b"orphan before").expect("orphan target before-image");
        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path: ProjectRelativePath::new("pending.txt").expect("pending path"),
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("pending batch is journaled with an owned backup");
        std::fs::write(&target, b"after").expect("simulate installed patch");

        let orphan_command = CommandId::new();
        let orphan_batch = CommandId::new();
        let orphan_backup = CommandId::new();
        stage_directory(&root, true).expect("backup directory exists");
        std::fs::write(backup_path(&root, orphan_backup), b"corrupt backup")
            .expect("write corrupt owned backup");
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO patch_batch_backup_ownership
                     (command_id,backup_id,project_id,root_identity,run_id,batch_id,path,
                      expected_hash,batch_size,state)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,'preparing')",
                    params![
                        orphan_command.to_string(),
                        orphan_backup.to_string(),
                        project.to_string(),
                        root.to_string_lossy().as_ref(),
                        run.to_string(),
                        orphan_batch.to_string(),
                        "interrupted.txt",
                        ContentHash::sha256(b"orphan before").as_str(),
                    ],
                )?;
                Ok(())
            })
            .expect("simulate an interrupted backup reservation");

        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("project enters recovery")
        else {
            panic!("pending batch requires recovery");
        };

        assert!(matches!(
            store.recover_project_patch_batches(&root, project, 10, &recovery.as_ref()),
            Err(StoreError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(&target).expect("malformed ownership blocks restoration"),
            b"after"
        );
    }

    #[test]
    fn concurrent_patch_batch_prepares_cannot_both_claim_the_project() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit: _permit,
            operation,
            ..
        } = prepared_install();
        let target = root.join("shared.txt");
        std::fs::write(&target, b"before").expect("before image");
        let before_hash = ContentHash::sha256(b"before");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers = [b"after one".as_slice(), b"after two".as_slice()].map(|after| {
            let store = store.clone();
            let root = root.clone();
            let barrier = barrier.clone();
            let operation = operation.clone();
            let write = PatchRecoveryWrite {
                command_id: CommandId::new(),
                path: ProjectRelativePath::new("shared.txt").expect("target path"),
                before_hash: Some(before_hash.clone()),
                after_hash: Some(ContentHash::sha256(after)),
            };
            std::thread::spawn(move || {
                barrier.wait();
                store.prepare_project_patch_batch(
                    CommandId::new(),
                    root,
                    project,
                    run,
                    1,
                    &[write],
                    fence,
                    &operation,
                )
            })
        });
        let outcomes = workers.map(|worker| worker.join().expect("prepare worker finishes"));
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Err(StoreError::RecoveryRequired)))
                .count(),
            1
        );
        assert_eq!(
            std::fs::read(target).expect("target remains unchanged"),
            b"before"
        );
    }

    #[test]
    fn staged_write_receipts_cannot_be_replayed_through_another_project_permit() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project: _,
            run,
            fence,
            permit,
            operation,
            command,
        } = prepared_install();
        store
            .install_staged_write(&root, command, fence, &operation)
            .expect("original project installs its staged write");

        let foreign_project = ProjectId::new();
        store
            .create_project(CommandId::new(), foreign_project, "Foreign project")
            .expect("foreign project is created");
        let foreign_permit = store
            .begin_project_operation(foreign_project)
            .expect("foreign operation is admitted");
        let foreign_operation = foreign_permit.as_ref();

        assert!(matches!(
            store.prepare_staged_write(
                command,
                &root,
                foreign_project,
                run,
                ProjectRelativePath::new("result.txt").expect("target path"),
                None,
                b"staged bytes",
                fence,
                &foreign_operation,
            ),
            Err(StoreError::InvalidOperationPermit)
        ));
        assert!(matches!(
            store.install_staged_write(&root, command, fence, &foreign_operation),
            Err(StoreError::InvalidOperationPermit)
        ));

        drop((foreign_permit, permit));
        assert_eq!(
            std::fs::read(root.join("result.txt")).expect("installed file remains"),
            b"staged bytes"
        );
    }

    #[test]
    fn startup_reclaims_preparing_backup_without_sweeping_unowned_files() {
        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("before.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path,
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("backup reservation and journal are durable");
        let backup_id = store
            .with_connection(|connection| {
                let value: String = connection.query_row(
                    "SELECT backup_id FROM patch_batch_backup_ownership WHERE command_id=?1",
                    [command.to_string()],
                    |row| row.get(0),
                )?;
                parse_id(&value)
            })
            .expect("backup token is readable");
        let owned_backup = backup_path(&root, backup_id);
        let unrelated_backup = root.join(".hull/staging/unowned.backup");
        std::fs::write(&unrelated_backup, b"unowned file").expect("unowned backup-like file");

        store
            .with_connection(|connection| {
                connection.execute(
                    "DELETE FROM staged_writes WHERE recovery_batch_id=?1",
                    [batch.to_string()],
                )?;
                connection.execute(
                    "UPDATE patch_batch_backup_ownership SET state='preparing' WHERE batch_id=?1",
                    [batch.to_string()],
                )?;
                Ok(())
            })
            .expect("simulate a crash after backup creation but before journal activation");
        assert!(
            store
                .startup_recovery_snapshot(project, 10, 10)
                .expect("startup snapshot includes ownership")
                .pending_patch_backup_ownership
        );

        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("startup recovery lease starts")
        else {
            panic!("owned backup requires startup recovery");
        };
        assert_eq!(
            store
                .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
                .expect("only durably owned backup is reclaimed"),
            0
        );
        assert!(!owned_backup.exists(), "preparing backup is removed");
        assert_eq!(
            std::fs::read(&unrelated_backup).expect("unowned backup-like file remains"),
            b"unowned file"
        );
        let remaining: i64 = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT COUNT(*) FROM patch_batch_backup_ownership WHERE project_id=?1",
                    [project.to_string()],
                    |row| row.get(0),
                )?)
            })
            .expect("ownership state is readable");
        assert_eq!(remaining, 0);
    }

    #[cfg(unix)]
    #[test]
    // One lifecycle scenario intentionally covers settlement, blocked cleanup, and retry.
    #[allow(clippy::too_many_lines)]
    fn settled_cleanup_keeps_ownership_until_a_blocked_backup_can_be_removed() {
        use std::os::unix::fs::symlink;

        let PreparedInstall {
            _directory,
            store,
            root,
            project,
            run,
            fence,
            permit,
            operation,
            ..
        } = prepared_install();
        let path = ProjectRelativePath::new("settled.txt").expect("target path");
        let target = root.join(path.as_str());
        std::fs::write(&target, b"before").expect("before image");
        store
            .capture_project_mutation_before(&root, project, run, fence.seat, 1, &path, fence)
            .expect("before snapshot is durable");
        let command = CommandId::new();
        let batch = CommandId::new();
        store
            .prepare_project_patch_batch(
                batch,
                &root,
                project,
                run,
                1,
                &[PatchRecoveryWrite {
                    command_id: command,
                    path: path.clone(),
                    before_hash: Some(ContentHash::sha256(b"before")),
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("batch and backup ownership are durable");
        let backup_id = store
            .with_connection(|connection| {
                let value: String = connection.query_row(
                    "SELECT backup_id FROM patch_batch_backup_ownership WHERE command_id=?1",
                    [command.to_string()],
                    |row| row.get(0),
                )?;
                parse_id(&value)
            })
            .expect("backup token is readable");
        let backup = backup_path(&root, backup_id);
        let sentinel = root.join("sentinel.txt");
        std::fs::write(&sentinel, b"must not be followed").expect("symlink target");
        std::fs::remove_file(&backup).expect("remove original backup for symlink simulation");
        symlink(&sentinel, &backup).expect("replace backup with a symlink");
        std::fs::write(&target, b"after").expect("simulate installed target");
        let stage_temp = patch_stage_temp_path(&target, command);
        std::fs::write(&stage_temp, b"payload temp").expect("staged payload temp");
        store
            .complete_project_patch_batch(
                batch,
                &root,
                project,
                run,
                fence.seat,
                1,
                &[ProjectMutationAfterImage {
                    path,
                    after_hash: Some(ContentHash::sha256(b"after")),
                }],
                fence,
                &operation,
            )
            .expect("database settlement commits even if cleanup is deferred");
        let state: String = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT state FROM patch_batch_backup_ownership WHERE command_id=?1",
                    [command.to_string()],
                    |row| row.get(0),
                )?)
            })
            .expect("cleanup ownership remains durable");
        assert_eq!(state, "cleanup_pending");
        assert!(
            stage_temp.exists(),
            "preflight failure preserves every cleanup payload"
        );

        drop((operation, permit));
        let RecoveryStart::Lease(recovery) = store
            .begin_project_recovery(project)
            .expect("startup recovery lease starts")
        else {
            panic!("cleanup-pending ownership requires recovery");
        };
        assert!(
            store
                .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
                .is_err()
        );
        assert!(
            std::fs::symlink_metadata(&backup)
                .expect("unowned symlink remains")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("symlink target was not followed"),
            b"must not be followed"
        );
        let still_owned: i64 = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT COUNT(*) FROM patch_batch_backup_ownership WHERE command_id=?1
                     AND state='cleanup_pending'",
                    [command.to_string()],
                    |row| row.get(0),
                )?)
            })
            .expect("ownership state remains readable");
        assert_eq!(still_owned, 1);

        std::fs::remove_file(&backup).expect("remove blocking symlink");
        std::fs::write(&backup, b"before").expect("restore owned backup bytes for retry");
        store
            .recover_project_patch_batches(&root, project, 10, &recovery.as_ref())
            .expect("retry removes the owned backup and then its marker");
        assert!(!backup.exists());
        assert!(
            !stage_temp.exists(),
            "successful retry also removes payload temp"
        );
        let remaining: i64 = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT COUNT(*) FROM patch_batch_backup_ownership WHERE command_id=?1",
                    [command.to_string()],
                    |row| row.get(0),
                )?)
            })
            .expect("ownership state is readable");
        assert_eq!(remaining, 0);
        assert_eq!(
            std::fs::read(&target).expect("settled target remains installed"),
            b"after"
        );
    }
}
