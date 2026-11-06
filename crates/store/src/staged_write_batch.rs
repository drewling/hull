use super::execution::validate_run_project;
use super::receipts::{payload_hash, replay_receipt, save_receipt};
use super::staged_write::{
    canonical_project_root, checked_target_path, hash_file_if_present, stage_directory,
};
use super::{
    Actor, AggregateId, CommandId, ContentHash, DomainEvent, FileWriteBatchOutcome,
    FileWriteConflictReason, OwnerFence, ProjectId, ProjectRelativePath, RunContext, RunId, Store,
    StoreError, Timestamp, append_event, ensure_no_project_human_control,
    is_queue_less_execution_task, load_run_context, validate_fence, validate_run_owner,
    validate_unblocked_pending_obligation,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub use hull_core::FileWriteBatchOutcome as StagedWriteBatchOutcome;

pub struct StagedWriteBatchMember<R> {
    pub path: ProjectRelativePath,
    pub expected_hash: Option<ContentHash>,
    pub after: Option<R>,
    pub discard_snapshot_on_rollback: bool,
    pub undo_unavailable_on_install: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedWriteBatchMemberIntent {
    pub command_id: CommandId,
    pub member_index: u32,
    pub path: ProjectRelativePath,
    pub before_hash: Option<ContentHash>,
    pub after_hash: Option<ContentHash>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedWriteBatchIntent {
    pub command_id: CommandId,
    pub members: Vec<StagedWriteBatchMemberIntent>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedWriteBatchMemberResult {
    pub command_id: CommandId,
    pub member_index: u32,
    pub path: ProjectRelativePath,
    pub before_hash: Option<ContentHash>,
    pub after_hash: Option<ContentHash>,
    pub observed_hash: Option<ContentHash>,
    pub conflict_reason: Option<FileWriteConflictReason>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedWriteBatchResult {
    pub command_id: CommandId,
    pub outcome: StagedWriteBatchOutcome,
    pub members: Vec<StagedWriteBatchMemberResult>,
}

#[derive(Clone)]
struct BatchRow {
    member: StagedWriteBatchMemberIntent,
    project: ProjectId,
    root_identity: String,
    run: RunId,
    mutation_round_id: Option<i64>,
    discard_snapshot_on_rollback: bool,
    undo_unavailable_round_id: Option<i64>,
    state: String,
    outcome: Option<String>,
}

struct BatchRollback {
    observed: Vec<Option<ContentHash>>,
    conflicts: Vec<Option<FileWriteConflictReason>>,
}

fn batch_directory(root: &Path, batch_id: CommandId) -> PathBuf {
    root.join(".hull")
        .join("staging")
        .join(format!("batch-{batch_id}"))
}

fn batch_member_path(root: &Path, batch_id: CommandId, index: u32, suffix: &str) -> PathBuf {
    batch_directory(root, batch_id).join(format!("{index}.{suffix}"))
}

fn read_hash(value: Option<String>) -> Result<Option<ContentHash>, StoreError> {
    value
        .map(ContentHash::new)
        .transpose()
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn load_batch_rows(
    transaction: &Transaction<'_>,
    batch_id: CommandId,
) -> Result<Vec<BatchRow>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT command_id,member_index,project_id,root_identity,run_id,path,expected_hash,new_hash,mutation_round_id,discard_snapshot_on_rollback,undo_unavailable_round_id,state,batch_outcome
           FROM staged_writes WHERE batch_id=?1 ORDER BY member_index",
    )?;
    let rows = statement.query_map([batch_id.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<i64>>(8)?,
            row.get::<_, bool>(9)?,
            row.get::<_, Option<i64>>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, Option<String>>(12)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        let (
            command,
            index,
            project,
            root_identity,
            run,
            path,
            before_hash,
            after_hash,
            mutation_round_id,
            discard_snapshot_on_rollback,
            undo_unavailable_round_id,
            state,
            outcome,
        ) = row?;
        let member = StagedWriteBatchMemberIntent {
            command_id: super::parse_id(&command)?,
            member_index: u32::try_from(index)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            path: ProjectRelativePath::new(path)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            before_hash: read_hash(before_hash)?,
            after_hash: read_hash(after_hash)?,
        };
        result.push(BatchRow {
            member,
            project: super::parse_id(&project)?,
            root_identity,
            run: super::parse_id(&run)?,
            mutation_round_id,
            discard_snapshot_on_rollback,
            undo_unavailable_round_id,
            state,
            outcome,
        });
    }
    if result.is_empty() {
        return Err(StoreError::StagedWriteNotFound);
    }
    Ok(result)
}

fn try_install_batch_files(
    root: &Path,
    batch_id: CommandId,
    rows: &[BatchRow],
) -> Result<bool, StoreError> {
    for row in rows {
        let target = checked_target_path(root, &row.member.path, false)?;
        if hash_file_if_present(&target)? != row.member.before_hash {
            return Ok(false);
        }
        if let Some(expected_after) = &row.member.after_hash {
            let stage = batch_member_path(root, batch_id, row.member.member_index, "stage");
            if hash_file_if_present(&stage)?.as_ref() != Some(expected_after) {
                return Ok(false);
            }
        }
        if let Some(expected_before) = &row.member.before_hash {
            let backup = batch_member_path(root, batch_id, row.member.member_index, "backup");
            if hash_file_if_present(&backup)?.as_ref() != Some(expected_before) {
                return Ok(false);
            }
        }
    }

    for row in rows {
        let target = checked_target_path(root, &row.member.path, false)?;
        // Recheck at the point of mutation as well as during the group preflight.
        // This narrows the window in which an external edit could be overwritten.
        if hash_file_if_present(&target)? != row.member.before_hash {
            return Ok(false);
        }
        match row.member.after_hash {
            Some(_) => {
                let stage = batch_member_path(root, batch_id, row.member.member_index, "stage");
                if fs::rename(&stage, &target).is_err() {
                    return Ok(false);
                }
            }
            None => match fs::remove_file(&target) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Ok(false),
            },
        }
        if sync_directory(target.parent().ok_or(StoreError::InvalidStagedWritePath)?).is_err()
            || (row.member.after_hash.is_some()
                && sync_directory(&batch_directory(root, batch_id)).is_err())
            || hash_file_if_present(&target)? != row.member.after_hash
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn batch_result(
    batch_id: CommandId,
    outcome: StagedWriteBatchOutcome,
    rows: &[BatchRow],
    observed: &[Option<ContentHash>],
    conflicts: &[Option<FileWriteConflictReason>],
) -> StagedWriteBatchResult {
    StagedWriteBatchResult {
        command_id: batch_id,
        outcome,
        members: rows
            .iter()
            .enumerate()
            .map(|(index, row)| StagedWriteBatchMemberResult {
                command_id: row.member.command_id,
                member_index: row.member.member_index,
                path: row.member.path.clone(),
                before_hash: row.member.before_hash.clone(),
                after_hash: row.member.after_hash.clone(),
                observed_hash: observed.get(index).cloned().flatten(),
                conflict_reason: conflicts.get(index).copied().flatten(),
            })
            .collect(),
    }
}

fn sync_directory(path: &Path) -> Result<(), StoreError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

fn copy_and_hash(
    reader: &mut impl Read,
    writer: &mut impl Write,
) -> Result<ContentHash, StoreError> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        writer.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
    }
    let mut encoded = String::with_capacity(64);
    for byte in digest.finalize() {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").map_err(|_| StoreError::MalformedRecord)?;
    }
    ContentHash::new(encoded)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

impl Store {
    /// Durably stages every member and its before-image before recording a batch receipt.
    ///
    /// The filesystem changes are sequential. If preparation stops partway through, reconciliation
    /// settles the batch as rolled back and never replays its after-images.
    ///
    /// # Errors
    /// Returns an error when the owner or mutation round is invalid, a revision has changed, or
    /// durable staging and Store persistence fail.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn prepare_staged_write_batch<R: Read>(
        &self,
        batch_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        tool_round: u64,
        members: Vec<StagedWriteBatchMember<R>>,
        fence: OwnerFence,
    ) -> Result<StagedWriteBatchIntent, StoreError> {
        if members.is_empty() {
            return Err(StoreError::InvalidProjectMutation);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let staging = stage_directory(&root, true)?;
        let temporary = staging.join(format!(".batch-preparing-{batch_id}"));
        fs::create_dir(&temporary)?;
        let stable = batch_directory(&root, batch_id);
        let result = (|| {
            let mut unique = HashSet::with_capacity(members.len());
            let mut member_rows = Vec::with_capacity(members.len());
            for (offset, member) in members.into_iter().enumerate() {
                if !unique.insert(member.path.clone()) {
                    return Err(StoreError::InvalidProjectMutation);
                }
                let index = u32::try_from(offset)
                    .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                let after_hash = if let Some(mut after) = member.after {
                    let stage = temporary.join(format!("{index}.stage"));
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&stage)?;
                    let hash = copy_and_hash(&mut after, &mut file)?;
                    file.sync_all()?;
                    Some(hash)
                } else {
                    None
                };
                member_rows.push((
                    StagedWriteBatchMemberIntent {
                        command_id: CommandId::new(),
                        member_index: index,
                        path: member.path,
                        before_hash: member.expected_hash,
                        after_hash,
                    },
                    member.discard_snapshot_on_rollback,
                    member.undo_unavailable_on_install,
                ));
            }
            sync_directory(&temporary)?;
            let payload_members = member_rows
                .iter()
                .map(|(member, discard, unavailable)| {
                    (
                        &member.path,
                        &member.before_hash,
                        &member.after_hash,
                        discard,
                        unavailable,
                    )
                })
                .collect::<Vec<_>>();
            let hash = payload_hash(
                "prepare_staged_write_batch",
                &(
                    &root_identity,
                    project,
                    run,
                    tool_round,
                    fence,
                    payload_members,
                ),
            )?;
            let stable_for_cleanup = stable.clone();
            let temporary_for_cleanup = temporary.clone();
            let result = self.with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                validate_run_project(&transaction, run, project)?;
                if let Some(intent) = replay_receipt(&transaction, batch_id, &hash)? {
                    return Ok(intent);
                }
                validate_fence(&transaction, fence)?;
                validate_run_owner(&transaction, run, project, fence)?;
                let context: RunContext = load_run_context(&transaction, run)?;
                let task = context.task;
                if !is_queue_less_execution_task(&transaction, task)? {
                    validate_unblocked_pending_obligation(&transaction, task, fence.seat)?;
                }
                let round = i64::try_from(tool_round)
                    .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
                let mutation_round_id: Option<i64> = transaction
                    .query_row(
                        "SELECT id FROM project_mutation_rounds
                          WHERE project_id=?1 AND run_id=?2 AND seat_id=?3 AND tool_round=?4",
                        params![project.to_string(), run.to_string(), fence.seat.to_string(), round],
                        |row| row.get(0),
                    )
                    .optional()?;
                let mutation_round_id = mutation_round_id.ok_or(StoreError::InvalidProjectMutation)?;
                let scope = &context.scope;
                for (member, _, _) in &member_rows {
                    let target = checked_target_path(&root, &member.path, false)?;
                    if hash_file_if_present(&target)? != member.before_hash {
                        return Err(StoreError::RevisionConflict);
                    }
                    if let Some(expected) = &member.before_hash {
                        let backup = temporary.join(format!("{}.backup", member.member_index));
                        let mut source = File::open(&target)?;
                        let mut destination =
                            OpenOptions::new().write(true).create_new(true).open(&backup)?;
                        let copied = copy_and_hash(&mut source, &mut destination)?;
                        destination.sync_all()?;
                        if &copied != expected {
                            return Err(StoreError::RevisionConflict);
                        }
                    }
                }
                sync_directory(&temporary)?;
                if stable.exists() {
                    return Err(StoreError::StageFileConflict);
                }
                fs::rename(&temporary, &stable)?;
                sync_directory(&staging)?;
                for (member, discard, unavailable) in &member_rows {
                    let unavailable_round_id = if *unavailable {
                        Some(mutation_round_id)
                    } else {
                        None
                    };
                    transaction.execute(
                        "INSERT INTO staged_writes(command_id,batch_id,member_index,mutation_round_id,discard_snapshot_on_rollback,project_id,root_identity,run_id,path,expected_hash,new_hash,after_exists,state,undo_unavailable_round_id)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'pending',?13)",
                        params![
                            member.command_id.to_string(), batch_id.to_string(),
                            i64::from(member.member_index), mutation_round_id, discard,
                            project.to_string(), &root_identity, run.to_string(), member.path.as_str(),
                            member.before_hash.as_ref().map(ContentHash::as_str),
                            member.after_hash.as_ref().map(ContentHash::as_str),
                            member.after_hash.is_some(), unavailable_round_id,
                        ],
                    )?;
                    append_event(
                        &transaction,
                        scope,
                        AggregateId::Run(run),
                        1,
                        member.command_id,
                        Actor::Seat(fence.seat),
                        DomainEvent::FileWriteBatchIntent {
                            batch: batch_id,
                            member: member.command_id,
                            path: member.path.clone(),
                            expected_hash: member.before_hash.clone(),
                            new_hash: member.after_hash.clone(),
                        },
                    )?;
                }
                let intent = StagedWriteBatchIntent {
                    command_id: batch_id,
                    members: member_rows.iter().map(|(member, _, _)| member.clone()).collect(),
                };
                save_receipt(&transaction, &hash, &intent)?;
                transaction.commit()?;
                Ok(intent)
            });
            if result.is_err() {
                let has_rows = self
                    .with_connection(|connection| {
                        connection
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM staged_writes WHERE batch_id=?1)",
                                [batch_id.to_string()],
                                |row| row.get::<_, bool>(0),
                            )
                            .map_err(StoreError::from)
                    })
                    .unwrap_or(true);
                if !has_rows {
                    let _ = fs::remove_dir_all(stable_for_cleanup);
                }
            }
            let _ = fs::remove_dir_all(temporary_for_cleanup);
            result
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&temporary);
        }
        result
    }

    /// Filesystem changes are sequential. If installation stops partway through, Store restores
    /// every member still at its after-image. A third-party hash is never overwritten.
    ///
    /// # Errors
    /// Returns an error for invalid ownership, Store persistence failures, or filesystem failures
    /// that prevent safe installation or compensation. Conflicts are returned in the result.
    pub fn install_staged_write_batch(
        &self,
        project_root: impl AsRef<Path>,
        batch_id: CommandId,
        fence: OwnerFence,
    ) -> Result<StagedWriteBatchResult, StoreError> {
        let root = canonical_project_root(project_root.as_ref())?;
        let rows = self.load_batch(batch_id)?;
        if rows
            .iter()
            .any(|row| row.root_identity != root.to_string_lossy())
        {
            return Ok(batch_result(
                batch_id,
                StagedWriteBatchOutcome::Conflict,
                &rows,
                &vec![None; rows.len()],
                &vec![Some(FileWriteConflictReason::ProjectRootChanged); rows.len()],
            ));
        }
        if let Some(result) = settled_batch_result(batch_id, &rows)? {
            return Ok(result);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let rows = load_batch_rows(&transaction, batch_id)?;
            if let Some(result) = settled_batch_result(batch_id, &rows)? {
                transaction.commit()?;
                return Ok(result);
            }
            let first = rows.first().ok_or(StoreError::StagedWriteNotFound)?;
            validate_run_project(&transaction, first.run, first.project)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, first.run, first.project, fence)?;
            let context: RunContext = load_run_context(&transaction, first.run)?;
            let task = context.task;
            if !is_queue_less_execution_task(&transaction, task)? {
                validate_unblocked_pending_obligation(&transaction, task, fence.seat)?;
            }
            let install_error = !try_install_batch_files(&root, batch_id, &rows)?;
            if install_error {
                return rollback_batch(transaction, &root, batch_id, &rows, &context, fence);
            }
            settle_batch_installed(&transaction, batch_id, &rows, &context, fence)?;
            transaction.commit()?;
            let _ = fs::remove_dir_all(batch_directory(&root, batch_id));
            let observed = rows
                .iter()
                .map(|row| row.member.after_hash.clone())
                .collect::<Vec<_>>();
            Ok(batch_result(
                batch_id,
                StagedWriteBatchOutcome::Installed,
                &rows,
                &observed,
                &vec![None; rows.len()],
            ))
        })
    }

    /// Rolls back pending batches for a project after interruption or cancellation.
    ///
    /// A prepared-only batch is settled `RolledBack`. Reconciliation never retries its after-images.
    ///
    /// # Errors
    /// Returns an error if the project root cannot be read, the Store cannot reconcile a batch, or
    /// the requested bound is outside the supported range. Per-member conflicts are returned.
    pub fn reconcile_staged_write_batches_for_project(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<StagedWriteBatchResult>, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let batch_ids = self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT DISTINCT batch_id FROM staged_writes
                  WHERE project_id=?1 AND batch_id IS NOT NULL AND state='pending'
                  ORDER BY batch_id LIMIT ?2",
            )?;
            let limit = i64::try_from(max_records + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let rows = statement.query_map(params![project.to_string(), limit], |row| {
                row.get::<_, String>(0)
            })?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(super::parse_id(&row?)?);
            }
            if ids.len() > max_records {
                return Err(StoreError::LimitExceeded);
            }
            Ok(ids)
        })?;
        let mut results = Vec::with_capacity(batch_ids.len());
        for batch_id in batch_ids {
            results.push(self.reconcile_one_batch(&root, project, batch_id)?);
        }
        self.clean_batch_artifacts(&root)?;
        Ok(results)
    }

    fn load_batch(&self, batch_id: CommandId) -> Result<Vec<BatchRow>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let rows = load_batch_rows(&transaction, batch_id)?;
            transaction.commit()?;
            Ok(rows)
        })
    }

    fn reconcile_one_batch(
        &self,
        root: &Path,
        project: ProjectId,
        batch_id: CommandId,
    ) -> Result<StagedWriteBatchResult, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let rows = load_batch_rows(&transaction, batch_id)?;
            let first = rows.first().ok_or(StoreError::StagedWriteNotFound)?;
            if first.project != project {
                return Err(StoreError::ProjectNotFound);
            }
            if let Some(result) = settled_batch_result(batch_id, &rows)? {
                transaction.commit()?;
                return Ok(result);
            }
            let context: RunContext = load_run_context(&transaction, first.run)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            if root.to_string_lossy() != first.root_identity {
                return Ok(batch_result(
                    batch_id,
                    StagedWriteBatchOutcome::Conflict,
                    &rows,
                    &vec![None; rows.len()],
                    &vec![Some(FileWriteConflictReason::ProjectRootChanged); rows.len()],
                ));
            }
            rollback_batch(transaction, root, batch_id, &rows, &context, context.owner)
        })
    }

    fn clean_batch_artifacts(&self, root: &Path) -> Result<(), StoreError> {
        let staging = match stage_directory(root, false) {
            Ok(staging) => staging,
            Err(StoreError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        for entry in fs::read_dir(&staging)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(batch_text) = name.strip_prefix("batch-") else {
                continue;
            };
            let Ok(batch_id) = super::parse_id::<CommandId>(batch_text) else {
                continue;
            };
            let has_pending = self.with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM staged_writes WHERE batch_id=?1 AND state='pending')",
                        [batch_id.to_string()],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(StoreError::from)
            })?;
            if !has_pending && entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }
}

fn settled_batch_result(
    batch_id: CommandId,
    rows: &[BatchRow],
) -> Result<Option<StagedWriteBatchResult>, StoreError> {
    if rows.iter().any(|row| row.state == "pending") {
        return Ok(None);
    }
    let outcomes = rows
        .iter()
        .map(|row| row.outcome.as_deref().ok_or(StoreError::MalformedRecord))
        .collect::<Result<Vec<_>, _>>()?;
    if outcomes.iter().any(|outcome| *outcome != outcomes[0]) {
        return Err(StoreError::MalformedRecord);
    }
    let (outcome, observed) = match outcomes[0] {
        "installed" => (
            StagedWriteBatchOutcome::Installed,
            rows.iter()
                .map(|row| row.member.after_hash.clone())
                .collect::<Vec<_>>(),
        ),
        "rolled_back" => (
            StagedWriteBatchOutcome::RolledBack,
            rows.iter()
                .map(|row| row.member.before_hash.clone())
                .collect::<Vec<_>>(),
        ),
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok(Some(batch_result(
        batch_id,
        outcome,
        rows,
        &observed,
        &vec![None; rows.len()],
    )))
}

fn rollback_batch(
    transaction: Transaction<'_>,
    root: &Path,
    batch_id: CommandId,
    rows: &[BatchRow],
    context: &RunContext,
    actor: OwnerFence,
) -> Result<StagedWriteBatchResult, StoreError> {
    let BatchRollback {
        observed,
        conflicts,
    } = rollback_batch_files(root, batch_id, rows)?;
    if conflicts.iter().any(Option::is_some) {
        return Ok(batch_result(
            batch_id,
            StagedWriteBatchOutcome::Conflict,
            rows,
            &observed,
            &conflicts,
        ));
    }
    settle_batch_rolled_back(
        &transaction,
        batch_id,
        rows,
        &observed,
        &conflicts,
        context,
        actor,
    )?;
    transaction.commit()?;
    let _ = fs::remove_dir_all(batch_directory(root, batch_id));
    Ok(batch_result(
        batch_id,
        StagedWriteBatchOutcome::RolledBack,
        rows,
        &observed,
        &conflicts,
    ))
}

fn rollback_batch_files(
    root: &Path,
    batch_id: CommandId,
    rows: &[BatchRow],
) -> Result<BatchRollback, StoreError> {
    let mut observed = Vec::with_capacity(rows.len());
    let mut conflicts = vec![None; rows.len()];
    let mut was_after = vec![false; rows.len()];
    for (index, row) in rows.iter().enumerate() {
        let target = checked_target_path(root, &row.member.path, false)?;
        let current = hash_file_if_present(&target)?;
        if current == row.member.before_hash {
            observed.push(current);
        } else if current == row.member.after_hash {
            was_after[index] = true;
            observed.push(current);
        } else {
            conflicts[index] = Some(FileWriteConflictReason::TargetChanged);
            observed.push(current);
        }
    }
    for index in (0..rows.len()).rev() {
        if !was_after[index] {
            continue;
        }
        let row = &rows[index];
        let target = checked_target_path(root, &row.member.path, false)?;
        if hash_file_if_present(&target)? != row.member.after_hash {
            conflicts[index] = Some(FileWriteConflictReason::TargetChanged);
            observed[index] = hash_file_if_present(&target)?;
            continue;
        }
        match row.member.before_hash {
            Some(_) => {
                let backup = batch_member_path(root, batch_id, row.member.member_index, "backup");
                if hash_file_if_present(&backup)? != row.member.before_hash {
                    return Err(StoreError::StageFileConflict);
                }
                let parent = target.parent().ok_or(StoreError::InvalidStagedWritePath)?;
                let restore = parent.join(format!(
                    ".hull-restore-{batch_id}-{}",
                    row.member.member_index
                ));
                if hash_file_if_present(&restore)?.as_ref() != row.member.before_hash.as_ref() {
                    if restore.exists() {
                        fs::remove_file(&restore)?;
                    }
                    let mut source = File::open(&backup)?;
                    let mut destination = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&restore)?;
                    let copied = copy_and_hash(&mut source, &mut destination)?;
                    destination.sync_all()?;
                    if Some(&copied) != row.member.before_hash.as_ref() {
                        let _ = fs::remove_file(&restore);
                        return Err(StoreError::StageFileConflict);
                    }
                }
                if hash_file_if_present(&target)? == row.member.after_hash {
                    fs::rename(&restore, &target)?;
                    sync_directory(parent)?;
                } else {
                    let _ = fs::remove_file(&restore);
                    conflicts[index] = Some(FileWriteConflictReason::TargetChanged);
                }
            }
            None => {
                if hash_file_if_present(&target)? == row.member.after_hash {
                    fs::remove_file(&target)?;
                    if let Some(parent) = target.parent() {
                        sync_directory(parent)?;
                    }
                } else {
                    conflicts[index] = Some(FileWriteConflictReason::TargetChanged);
                }
            }
        }
        observed[index] = hash_file_if_present(&target)?;
    }
    Ok(BatchRollback {
        observed,
        conflicts,
    })
}

fn settle_batch_rolled_back(
    transaction: &Transaction<'_>,
    batch_id: CommandId,
    rows: &[BatchRow],
    observed: &[Option<ContentHash>],
    conflicts: &[Option<FileWriteConflictReason>],
    context: &RunContext,
    actor: OwnerFence,
) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE staged_writes SET state='settled',batch_outcome='rolled_back',status=NULL,observed_hash=NULL,conflict_reason=NULL,undo_unavailable_round_id=NULL WHERE batch_id=?1 AND state='pending'",
        [batch_id.to_string()],
    )?;
    for row in rows {
        if row.discard_snapshot_on_rollback
            && let Some(round_id) = row.mutation_round_id
        {
            transaction.execute(
                "DELETE FROM project_mutation_snapshots WHERE round_id=?1 AND path=?2 AND state='pending'",
                params![round_id, row.member.path.as_str()],
            )?;
        }
    }
    let members = rows
        .iter()
        .enumerate()
        .map(|(index, row)| hull_core::FileWriteBatchMemberOutcome {
            command: row.member.command_id,
            path: row.member.path.clone(),
            new_hash: row.member.after_hash.clone(),
            observed_hash: observed.get(index).cloned().flatten(),
            conflict_reason: conflicts.get(index).copied().flatten(),
        })
        .collect();
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(context.run),
        2,
        batch_id,
        Actor::Seat(actor.seat),
        DomainEvent::FileWriteBatchSettled {
            batch: batch_id,
            outcome: FileWriteBatchOutcome::RolledBack,
            members,
        },
    )?;
    Ok(())
}

fn settle_batch_installed(
    transaction: &Transaction<'_>,
    batch_id: CommandId,
    rows: &[BatchRow],
    context: &RunContext,
    actor: OwnerFence,
) -> Result<(), StoreError> {
    let mut unavailable_rounds = HashSet::new();
    for row in rows {
        if let Some(round_id) = row.undo_unavailable_round_id {
            unavailable_rounds.insert(round_id);
        } else if let Some(round_id) = row.mutation_round_id {
            let changed = transaction.execute(
                "UPDATE project_mutation_snapshots SET after_hash=?1,state='installed' WHERE round_id=?2 AND path=?3",
                params![row.member.after_hash.as_ref().map(ContentHash::as_str), round_id, row.member.path.as_str()],
            )?;
            if changed != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
        }
    }
    for round_id in unavailable_rounds {
        transaction.execute(
            "UPDATE project_mutation_rounds SET state='unavailable' WHERE id=?1",
            [round_id],
        )?;
        transaction.execute(
            "DELETE FROM project_mutation_snapshots WHERE round_id=?1",
            [round_id],
        )?;
    }
    transaction.execute(
        "UPDATE staged_writes SET state='settled',batch_outcome='installed',status='installed',observed_hash=new_hash,conflict_reason=NULL,undo_unavailable_round_id=NULL WHERE batch_id=?1 AND state='pending'",
        [batch_id.to_string()],
    )?;
    let members = rows
        .iter()
        .map(|row| hull_core::FileWriteBatchMemberOutcome {
            command: row.member.command_id,
            path: row.member.path.clone(),
            new_hash: row.member.after_hash.clone(),
            observed_hash: row.member.after_hash.clone(),
            conflict_reason: None,
        })
        .collect();
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(context.run),
        2,
        batch_id,
        Actor::Seat(actor.seat),
        DomainEvent::FileWriteBatchSettled {
            batch: batch_id,
            outcome: FileWriteBatchOutcome::Installed,
            members,
        },
    )?;
    Ok(())
}
