use super::execution::validate_run_project;
use super::{
    Actor, AggregateId, CommandId, ContentHash, DomainEvent, FileWriteConflictReason,
    FileWriteReceipt, FileWriteStatus, OwnerFence, ProjectId, ProjectRelativePath, RunContext,
    RunId, Scope, SeatId, StagedWriteRecord, Store, StoreError, Timestamp, append_event,
    ensure_no_project_human_control, is_queue_less_execution_task, load_run_context, parse_id,
    payload_hash, replay_receipt, save_receipt, validate_fence, validate_run_owner,
    validate_unblocked_pending_obligation,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub mod portable_source_write;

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
            Ok(Some(hash_reader(&mut file)?))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ensure_stage_file_from_reader(
    root: &Path,
    command_id: CommandId,
    reader: &mut (impl Read + Seek),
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
    let result = (|| {
        reader.seek(SeekFrom::Start(0))?;
        if copy_and_hash(reader, &mut file)? != *new_hash {
            return Err(StoreError::StageFileConflict);
        }
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = result {
        drop(file);
        let _ = fs::remove_file(&stage);
        return Err(error);
    }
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
    let mut created_backup = false;
    let copy_result = (|| {
        let mut source = File::open(target)?;
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)?;
        created_backup = true;
        let hash = copy_and_hash(&mut source, &mut destination)?;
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
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_from_reader(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            Cursor::new(bytes),
            fence,
        )
    }

    /// Prepares a staged write from a seekable reader without collecting its contents in memory.
    /// The reader is hashed before the durable intent is written and verified again when staged.
    ///
    /// # Errors
    /// Returns the same authorization, validation, persistence, and filesystem errors as
    /// [`Store::prepare_staged_write`].
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_staged_write_from_reader<R: Read + Seek>(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        after: R,
        fence: OwnerFence,
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_inner(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            after,
            fence,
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
        tool_round: u64,
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_for_mutation_round_from_reader(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            Cursor::new(bytes),
            fence,
            tool_round,
        )
    }

    /// Prepares a reader-backed staged write whose installation invalidates this mutation round's
    /// undo snapshots when Store determines that a complete before-image was not retained.
    ///
    /// # Errors
    /// Returns the same authorization, validation, persistence, and filesystem errors as
    /// [`Store::prepare_staged_write_for_mutation_round`].
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_staged_write_for_mutation_round_from_reader<R: Read + Seek>(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        after: R,
        fence: OwnerFence,
        tool_round: u64,
    ) -> Result<FileWriteReceipt, StoreError> {
        self.prepare_staged_write_inner(
            command_id,
            project_root,
            project,
            run,
            path,
            expected_hash,
            after,
            fence,
            Some(tool_round),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(
        clippy::too_many_lines,
        reason = "Preparation must validate ownership, source revision, journal and staging in one transaction."
    )]
    pub(super) fn prepare_staged_write_inner<R: Read + Seek>(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        mut after: R,
        fence: OwnerFence,
        undo_unavailable_tool_round: Option<u64>,
        source_seat: Option<SeatId>,
    ) -> Result<FileWriteReceipt, StoreError> {
        let root = canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let new_hash = hash_reader(&mut after)?;
        after.seek(SeekFrom::Start(0))?;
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
            validate_run_project(&transaction, run, project)?;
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
            let task = context.task;
            let record_scope = &context.scope;
            if !is_queue_less_execution_task(&transaction, task)? {
                validate_unblocked_pending_obligation(&transaction, task, fence.seat)?;
            }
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
                record_scope,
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
        ensure_stage_file_from_reader(
            &root,
            command_id,
            &mut after,
            &receipt.new_hash,
            &receipt.path,
        )?;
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
    ) -> Result<StagedWriteRecord, StoreError> {
        self.install_staged_write_internal(project_root.as_ref(), command_id, fence, false)
    }

    fn install_staged_write_internal(
        &self,
        project_root: &Path,
        command_id: CommandId,
        fence: OwnerFence,
        use_recorded_owner: bool,
    ) -> Result<StagedWriteRecord, StoreError> {
        let intent = self.staged_write_intent(command_id)?;
        if let Some(record) = intent.settled {
            return Ok(record);
        }
        let root = canonical_project_root(project_root)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_run_project(&transaction, intent.run, intent.project)?;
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
        let task = context.task;
        if !is_queue_less_execution_task(transaction, task)? {
            validate_unblocked_pending_obligation(transaction, task, fence.seat)?;
        }

        let stage_directory = stage_directory(root, true)?;
        let stage = stage_path(root, command_id);
        let target = checked_target_path(root, &intent.path, true)?;
        let Some(stage_hash) = hash_file_if_present(&stage)? else {
            return Ok(StagedWriteInstallOutcome {
                status: FileWriteStatus::MissingStage,
                observed_hash: target_hash,
                conflict_reason: None,
            });
        };
        if stage_hash != intent.new_hash {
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

    /// Reconciles only existing pending intents for a project using each run's immutable owner.
    ///
    /// This startup-recovery path does not authorize new writes and is safe after ownership
    /// takeover because the durable intent was committed before the filesystem install.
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
    ) -> Result<Vec<StagedWriteRecord>, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let commands = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            let mut statement = transaction.prepare(
                "SELECT command_id FROM staged_writes WHERE project_id=?1 AND state='pending' AND batch_id IS NULL ORDER BY rowid LIMIT ?2",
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
            match self.install_staged_write_internal(&root, command, intent.owner_fence, true) {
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
