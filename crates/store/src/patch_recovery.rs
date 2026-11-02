use super::recovery_gate::{ProjectWorkerRef, RecoveryRef};
use super::staged_write::{canonical_project_root, checked_target_path, hash_file_if_present};
use super::{
    ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunId, SeatId, Store, StoreError,
    validate_fence, validate_run_owner,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{fs, path::Path};

/// One member of a patch whose pending before-image has already been captured.
#[derive(Clone, Debug)]
pub struct PatchRecoveryChange {
    pub path: ProjectRelativePath,
    pub before: Option<Vec<u8>>,
    pub before_mode: Option<u32>,
    pub after: Option<Vec<u8>>,
    pub after_mode: Option<u32>,
    pub newly_captured_snapshot: bool,
}

/// A validated member of a prepared patch journal.
#[derive(Clone, Debug)]
pub struct PatchRecoveryMember {
    pub path: ProjectRelativePath,
    pub before: Option<Vec<u8>>,
    pub before_mode: Option<u32>,
    pub before_hash: Option<ContentHash>,
    pub after_exists: bool,
    pub after_hash: Option<ContentHash>,
    pub after_mode: Option<u32>,
    pub newly_captured_snapshot: bool,
}

/// A complete, prepared patch journal loaded for startup reconciliation.
#[derive(Clone, Debug)]
pub struct PatchRecoveryBatch {
    pub project: ProjectId,
    pub run: RunId,
    pub seat: SeatId,
    pub tool_round: u64,
    pub root_identity: String,
    pub members: Vec<PatchRecoveryMember>,
}

type PreparedSnapshotRow = (String, bool, Option<Vec<u8>>, Option<String>, Option<i64>);
type PatchCommitRow = (
    Option<Vec<u8>>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    String,
);
type RecoveredPatchRow = (
    String,
    Option<Vec<u8>>,
    Option<i64>,
    i64,
    Option<String>,
    Option<i64>,
    i64,
    String,
);

impl Store {
    /// Marks a complete set of already-captured before-images as the prepared patch journal.
    /// The member count, after hashes, and prepared marker commit together before file installation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when ownership is stale, a file no longer matches its captured
    /// before-image, the journal is incomplete, or persistence fails.
    #[allow(
        clippy::too_many_lines,
        reason = "Preparation validates all member images within one journal transaction."
    )]
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_patch_recovery_batch(
        &self,
        project_root: &Path,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        fence: OwnerFence,
        changes: &[PatchRecoveryChange],
        worker: &ProjectWorkerRef,
    ) -> Result<(), StoreError> {
        let _use = worker.enter(self, project)?;
        if changes.is_empty() || tool_round == 0 {
            return Err(StoreError::InvalidProjectMutation);
        }
        if seat != fence.seat {
            return Err(StoreError::InvalidProjectMutation);
        }
        let root = canonical_project_root(project_root)?;
        let root_identity = root.to_string_lossy().into_owned();
        let mut seen = std::collections::HashSet::with_capacity(changes.len());
        for change in changes {
            if !seen.insert(change.path.as_str()) {
                return Err(StoreError::InvalidProjectMutation);
            }
            if (change.before.is_none() && change.before_mode.is_some())
                || change.before_mode.is_some_and(|mode| mode > 0o7777)
                || (change.after.is_none() && change.after_mode.is_some())
                || change.after_mode.is_some_and(|mode| mode > 0o7777)
            {
                return Err(StoreError::InvalidProjectMutation);
            }
            let target = checked_target_path(&root, &change.path, false)?;
            let observed = hash_file_if_present(&target)?;
            let expected = change
                .before
                .as_ref()
                .map(|bytes| ContentHash::sha256(bytes));
            let observed_mode = match fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                    return Err(StoreError::InvalidStagedWritePath);
                }
                Ok(metadata) => super::project_mutation::mode_from_metadata(&metadata),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if observed != expected || observed_mode != change.before_mode {
                return Err(StoreError::InvalidProjectMutation);
            }
        }
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        let member_count = i64::try_from(changes.len())
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            let round_id: i64 = transaction
                .query_row(
                    "SELECT id FROM project_mutation_rounds
                      WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4
                        AND root_identity=?5 AND state='available'
                        AND (patch_state IS NULL OR patch_state='committed')",
                    params![project.to_string(), seat.to_string(), run.to_string(), round, root_identity],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(StoreError::InvalidProjectMutation)?;
            let pending_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots WHERE round_id=?1 AND state='pending'",
                [round_id],
                |row| row.get(0),
            )?;
            let new_member_count = changes.iter().filter(|change| change.newly_captured_snapshot).count();
            if pending_count != i64::try_from(new_member_count).unwrap_or(i64::MAX) {
                return Err(StoreError::InvalidProjectMutation);
            }
            for change in changes {
                let snapshot: Option<PreparedSnapshotRow> = transaction
                    .query_row(
                        "SELECT state,before_exists,before_bytes,before_hash,patch_after_exists
                           FROM project_mutation_snapshots WHERE round_id=?1 AND path=?2",
                        params![round_id, change.path.as_str()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                    )
                    .optional()?;
                let Some((state, before_exists, before_bytes, before_hash, prior_patch_marker)) = snapshot else {
                    return Err(StoreError::InvalidProjectMutation);
                };
                let saved_before = if before_exists {
                    Some(before_bytes.ok_or(StoreError::InvalidProjectMutation)?)
                } else {
                    if before_bytes.is_some() {
                        return Err(StoreError::InvalidProjectMutation);
                    }
                    None
                };
                let valid_state = if change.newly_captured_snapshot {
                    state == "pending"
                        && saved_before == change.before
                        && parse_optional_hash(before_hash)?
                            == change.before.as_ref().map(|bytes| ContentHash::sha256(bytes))
                } else {
                    state == "installed"
                };
                if !valid_state || prior_patch_marker.is_some() {
                    return Err(StoreError::InvalidProjectMutation);
                }
                let after_hash = change.after.as_ref().map(|bytes| ContentHash::sha256(bytes).to_string());
                let updated = transaction.execute(
                    "UPDATE project_mutation_snapshots
                        SET patch_before_bytes=?1,patch_before_mode=?2,patch_after_exists=?3,patch_after_hash=?4,patch_after_mode=?5,patch_new_snapshot=?6
                      WHERE round_id=?7 AND path=?8 AND state=?9 AND patch_after_exists IS NULL",
                    params![
                        change.before.as_deref(),
                        change.before_mode.map(i64::from),
                        change.after.is_some(),
                        after_hash,
                        change.after_mode.map(i64::from),
                        change.newly_captured_snapshot,
                        round_id,
                        change.path.as_str(),
                        state,
                    ],
                )?;
                if updated != 1 {
                    return Err(StoreError::InvalidProjectMutation);
                }
            }
            let updated = transaction.execute(
                "UPDATE project_mutation_rounds SET patch_state='prepared',patch_member_count=?1
                  WHERE id=?2 AND (patch_state IS NULL OR patch_state='committed')",
                params![member_count, round_id],
            )?;
            if updated != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Loads and verifies all prepared patch journals for recovery. Any orphan or incomplete pending
    /// snapshot makes the load fail in full before Runtime can touch project files.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when a journal is malformed, incomplete, or cannot be read.
    #[allow(
        clippy::too_many_lines,
        reason = "Recovery loading validates the complete batch before allowing filesystem changes."
    )]
    pub fn load_patch_recovery_batches(
        &self,
        project: ProjectId,
        recovery: &RecoveryRef,
    ) -> Result<Vec<PatchRecoveryBatch>, StoreError> {
        let _use = recovery.enter(self, project)?;
        self.with_connection(|connection| {
            let prepared_count: i64 = connection.query_row(
                "SELECT COUNT(*) FROM project_mutation_rounds WHERE project_id=?1 AND patch_state='prepared'",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let pending_count: i64 = connection.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots s
                  JOIN project_mutation_rounds r ON r.id=s.round_id
                  WHERE r.project_id=?1 AND r.patch_state='prepared' AND s.state='pending'",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let expected_pending: i64 = connection.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots s
                  JOIN project_mutation_rounds r ON r.id=s.round_id
                  WHERE r.project_id=?1 AND r.patch_state='prepared'
                    AND s.patch_after_exists IS NOT NULL AND s.patch_new_snapshot=1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if prepared_count > 1 || pending_count != expected_pending {
                return Err(StoreError::MalformedRecord);
            }
            let mut statement = connection.prepare(
                "SELECT run_id,seat_id,tool_round,root_identity,id,patch_member_count
                   FROM project_mutation_rounds
                  WHERE project_id=?1 AND patch_state='prepared' ORDER BY id",
            )?;
            let rows = statement.query_map([project.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?;
            let mut batches = Vec::new();
            for row in rows {
                let (run, seat, round, root, round_id, expected_count) = row?;
                if expected_count <= 0 {
                    return Err(StoreError::MalformedRecord);
                }
                let mut snapshot_statement = connection.prepare(
                        "SELECT path,patch_before_bytes,patch_before_mode,patch_after_exists,patch_after_hash,patch_after_mode,patch_new_snapshot,state
                       FROM project_mutation_snapshots
                      WHERE round_id=?1 AND patch_after_exists IS NOT NULL ORDER BY id",
                )?;
                let snapshots = snapshot_statement.query_map([round_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                })?;
                let mut members = Vec::new();
                for snapshot in snapshots {
                    let (
                        path,
                        before,
                        before_mode,
                        after_exists,
                        after_hash,
                        after_mode,
                        new_snapshot,
                        state,
                    ) = snapshot?;
                    if !matches!(state.as_str(), "pending" | "installed")
                        || (state == "pending") != (new_snapshot == 1)
                        || !matches!(new_snapshot, 0 | 1)
                    {
                        return Err(StoreError::MalformedRecord);
                    }
                    let before_mode = before_mode
                        .map(|mode| {
                            u32::try_from(mode).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })
                        })
                        .transpose()?;
                    let after_mode = after_mode
                        .map(|mode| {
                            u32::try_from(mode).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })
                        })
                        .transpose()?;
                    if before.is_none() && before_mode.is_some()
                        || before_mode.is_some_and(|mode| mode > 0o7777)
                        || (after_exists == 0 && after_mode.is_some())
                        || after_mode.is_some_and(|mode| mode > 0o7777)
                    {
                        return Err(StoreError::MalformedRecord);
                    }
                    let before_hash = before.as_ref().map(|bytes| ContentHash::sha256(bytes));
                    let after_hash = parse_optional_hash(after_hash)?;
                    let after_exists = match after_exists {
                        0 if after_hash.is_none() => false,
                        1 if after_hash.is_some() => true,
                        _ => return Err(StoreError::MalformedRecord),
                    };
                    let path = ProjectRelativePath::new(path)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
                    members.push(PatchRecoveryMember {
                        path,
                        before,
                        before_mode,
                        before_hash,
                        after_exists,
                        after_hash,
                        after_mode,
                        newly_captured_snapshot: new_snapshot == 1,
                    });
                }
                if i64::try_from(members.len()).map_err(|source| {
                    StoreError::caused(StoreError::MalformedRecord, source)
                })? != expected_count {
                    return Err(StoreError::MalformedRecord);
                }
                batches.push(PatchRecoveryBatch {
                    project,
                    run: super::parse_id(&run)?,
                    seat: super::parse_id(&seat)?,
                    tool_round: u64::try_from(round)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    root_identity: root,
                    members,
                });
            }
            Ok(batches)
        })
    }

    /// Atomically promotes the complete pending journal to retained Undo history after install.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when ownership is stale, stored metadata differs from the submitted
    /// patch, or the transaction cannot be committed.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_patch_recovery_batch(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        fence: OwnerFence,
        changes: &[PatchRecoveryChange],
        worker: &ProjectWorkerRef,
    ) -> Result<(), StoreError> {
        let _use = worker.enter(self, project)?;
        if seat != fence.seat {
            return Err(StoreError::InvalidProjectMutation);
        }
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            let (round_id, expected_count): (i64, i64) = transaction
                .query_row(
                    "SELECT id,patch_member_count FROM project_mutation_rounds
                      WHERE project_id=?1 AND run_id=?2 AND seat_id=?3 AND tool_round=?4
                        AND patch_state='prepared'",
                    params![project.to_string(), run.to_string(), seat.to_string(), round],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(StoreError::InvalidProjectMutation)?;
            let pending_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots WHERE round_id=?1 AND state='pending'",
                [round_id],
                |row| row.get(0),
            )?;
            let new_count = changes.iter().filter(|change| change.newly_captured_snapshot).count();
            let member_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL",
                [round_id],
                |row| row.get(0),
            )?;
            if expected_count <= 0
                || pending_count != i64::try_from(new_count).unwrap_or(i64::MAX)
                || member_count != expected_count
                || i64::try_from(changes.len()).ok() != Some(expected_count)
            {
                return Err(StoreError::InvalidProjectMutation);
            }
            for change in changes {
                let stored: Option<PatchCommitRow> = transaction
                    .query_row(
                        "SELECT patch_before_bytes,patch_before_mode,patch_after_exists,patch_after_hash,patch_after_mode,patch_new_snapshot,state
                           FROM project_mutation_snapshots
                          WHERE round_id=?1 AND path=?2",
                        params![round_id, change.path.as_str()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
                    )
                    .optional()?;
                let Some((before, before_mode, after_exists, after_hash, after_mode, new_snapshot, state)) = stored else {
                    return Err(StoreError::InvalidProjectMutation);
                };
                if before != change.before
                    || before_mode != change.before_mode.map(i64::from)
                    || after_exists != Some(i64::from(change.after.is_some()))
                    || parse_optional_hash(after_hash)?
                        != change.after.as_ref().map(|bytes| ContentHash::sha256(bytes))
                    || after_mode != change.after_mode.map(i64::from)
                    || new_snapshot != Some(i64::from(change.newly_captured_snapshot))
                    || (state == "pending") != change.newly_captured_snapshot
                    || !matches!(state.as_str(), "pending" | "installed")
                {
                    return Err(StoreError::InvalidProjectMutation);
                }
            }
            let updated_snapshots = transaction.execute(
                "UPDATE project_mutation_snapshots
                    SET state='installed',after_hash=patch_after_hash,
                        patch_before_bytes=NULL,patch_before_mode=NULL,patch_after_exists=NULL,patch_after_hash=NULL,patch_after_mode=NULL,patch_new_snapshot=NULL
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL",
                [round_id],
            )?;
            if i64::try_from(updated_snapshots).ok() != Some(expected_count) {
                return Err(StoreError::InvalidProjectMutation);
            }
            let updated_round = transaction.execute(
                "UPDATE project_mutation_rounds SET patch_state='committed'
                  WHERE id=?1 AND patch_state='prepared' AND patch_member_count=?2",
                params![round_id, expected_count],
            )?;
            if updated_round != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Promotes a recovered journal to Undo history after Runtime verified that every file has the
    /// complete after-image. The recovery lease, not the expired run owner, authorizes this path.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when the recovery lease is invalid, the journal differs from the
    /// verified batch, or persistence fails.
    pub fn commit_recovered_patch_batch(
        &self,
        batch: &PatchRecoveryBatch,
        recovery: &RecoveryRef,
    ) -> Result<(), StoreError> {
        let _use = recovery.enter(self, batch.project)?;
        let round = i64::try_from(batch.tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (round_id, expected_count): (i64, i64) = transaction
                .query_row(
                    "SELECT id,patch_member_count FROM project_mutation_rounds
                      WHERE project_id=?1 AND run_id=?2 AND seat_id=?3 AND tool_round=?4
                        AND root_identity=?5 AND patch_state='prepared'",
                    params![
                        batch.project.to_string(),
                        batch.run.to_string(),
                        batch.seat.to_string(),
                        round,
                        batch.root_identity,
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(StoreError::InvalidProjectMutation)?;
            if expected_count <= 0
                || i64::try_from(batch.members.len()).ok() != Some(expected_count)
            {
                return Err(StoreError::InvalidProjectMutation);
            }
            validate_recovered_patch_members(&transaction, round_id, batch)?;
            let updated_snapshots = transaction.execute(
                "UPDATE project_mutation_snapshots
                    SET state='installed',after_hash=patch_after_hash,
                        patch_before_bytes=NULL,patch_before_mode=NULL,patch_after_exists=NULL,patch_after_hash=NULL,patch_after_mode=NULL,patch_new_snapshot=NULL
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL",
                [round_id],
            )?;
            if i64::try_from(updated_snapshots).ok() != Some(expected_count) {
                return Err(StoreError::InvalidProjectMutation);
            }
            let updated_round = transaction.execute(
                "UPDATE project_mutation_rounds SET patch_state='committed'
                  WHERE id=?1 AND patch_state='prepared' AND patch_member_count=?2",
                params![round_id, expected_count],
            )?;
            if updated_round != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes only the exact pending patch snapshots after Runtime has verified every target is
    /// restored to its before-image.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when ownership is stale, the prepared journal is incomplete, or
    /// persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_rolled_back_patch_batch(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        fence: OwnerFence,
        worker: &ProjectWorkerRef,
    ) -> Result<(), StoreError> {
        let _use = worker.enter(self, project)?;
        if seat != fence.seat {
            return Err(StoreError::InvalidProjectMutation);
        }
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        self.settle_prepared_batch(project, run, seat, round, None, None, Some(fence))
    }

    /// Clears patch metadata after Runtime verifies every target is restored to its before-image.
    /// Newly captured Undo rows are removed while any pre-existing Undo history is retained.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when the recovery lease is invalid, the journal is incomplete, or
    /// persistence fails.
    pub fn settle_recovered_patch_batch(
        &self,
        batch: &PatchRecoveryBatch,
        recovery: &RecoveryRef,
    ) -> Result<(), StoreError> {
        let _use = recovery.enter(self, batch.project)?;
        let round = i64::try_from(batch.tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        self.settle_prepared_batch(
            batch.project,
            batch.run,
            batch.seat,
            round,
            Some(batch.members.len()),
            Some(
                batch
                    .members
                    .iter()
                    .filter(|member| member.newly_captured_snapshot)
                    .count(),
            ),
            None,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Both owner-fenced and recovery-authorized callers share the same settlement transaction."
    )]
    fn settle_prepared_batch(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        round: i64,
        expected_members: Option<usize>,
        expected_new_members: Option<usize>,
        fence: Option<OwnerFence>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(fence) = fence {
                validate_fence(&transaction, fence)?;
                validate_run_owner(&transaction, run, project, fence)?;
            }
            let (round_id, expected_count): (i64, i64) = transaction
                .query_row(
                    "SELECT id,patch_member_count FROM project_mutation_rounds
                      WHERE project_id=?1 AND run_id=?2 AND seat_id=?3 AND tool_round=?4
                        AND patch_state='prepared'",
                    params![project.to_string(), run.to_string(), seat.to_string(), round],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(StoreError::InvalidProjectMutation)?;
            let pending_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots WHERE round_id=?1 AND state='pending'",
                [round_id],
                |row| row.get(0),
            )?;
            let member_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL",
                [round_id],
                |row| row.get(0),
            )?;
            let new_member_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM project_mutation_snapshots
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL AND patch_new_snapshot=1",
                [round_id],
                |row| row.get(0),
            )?;
            if expected_count <= 0
                || pending_count != new_member_count
                || member_count != expected_count
                || expected_members.is_some_and(|count| i64::try_from(count).ok() != Some(expected_count))
                || expected_new_members
                    .is_some_and(|count| i64::try_from(count).ok() != Some(new_member_count))
            {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.execute(
                "DELETE FROM project_mutation_snapshots
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL
                    AND patch_new_snapshot=1 AND state='pending'",
                [round_id],
            )?;
            let cleared = transaction.execute(
                "UPDATE project_mutation_snapshots
                    SET patch_before_bytes=NULL,patch_before_mode=NULL,patch_after_exists=NULL,patch_after_hash=NULL,patch_after_mode=NULL,patch_new_snapshot=NULL
                  WHERE round_id=?1 AND patch_after_exists IS NOT NULL",
                [round_id],
            )?;
            if i64::try_from(cleared).ok() != Some(expected_count - new_member_count) {
                return Err(StoreError::InvalidProjectMutation);
            }
            let updated_round = transaction.execute(
                "UPDATE project_mutation_rounds SET patch_state=NULL,patch_member_count=NULL
                  WHERE id=?1 AND patch_state='prepared' AND patch_member_count=?2",
                params![round_id, expected_count],
            )?;
            if updated_round != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.execute(
                "DELETE FROM project_mutation_rounds WHERE id=?1
                  AND NOT EXISTS(SELECT 1 FROM project_mutation_snapshots WHERE round_id=?1)",
                [round_id],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

fn validate_recovered_patch_members(
    transaction: &rusqlite::Transaction<'_>,
    round_id: i64,
    batch: &PatchRecoveryBatch,
) -> Result<(), StoreError> {
    let mut statement = transaction.prepare(
        "SELECT path,patch_before_bytes,patch_before_mode,patch_after_exists,patch_after_hash,patch_after_mode,patch_new_snapshot,state
           FROM project_mutation_snapshots
          WHERE round_id=?1 AND patch_after_exists IS NOT NULL ORDER BY id",
    )?;
    let rows = statement.query_map([round_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<Vec<u8>>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    let stored: Vec<RecoveredPatchRow> = rows.collect::<Result<_, _>>()?;
    if stored.len() != batch.members.len() {
        return Err(StoreError::InvalidProjectMutation);
    }
    for (row, member) in stored.iter().zip(&batch.members) {
        let (path, before, before_mode, after_exists, after_hash, after_mode, new_snapshot, state) =
            row;
        let before_mode = before_mode
            .map(|mode| {
                u32::try_from(mode)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .transpose()?;
        let stored_after_hash = parse_optional_hash(after_hash.clone())?;
        let after_mode = after_mode
            .map(|mode| {
                u32::try_from(mode)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .transpose()?;
        let stored_after_exists = match after_exists {
            0 if stored_after_hash.is_none() => false,
            1 if stored_after_hash.is_some() => true,
            _ => return Err(StoreError::InvalidProjectMutation),
        };
        if !matches!(state.as_str(), "pending" | "installed")
            || !matches!(*new_snapshot, 0 | 1)
            || (state == "pending") != (*new_snapshot == 1)
            || path != member.path.as_str()
            || before != &member.before
            || before_mode != member.before_mode
            || member
                .before
                .as_ref()
                .map(|bytes| ContentHash::sha256(bytes))
                != member.before_hash
            || stored_after_exists != member.after_exists
            || stored_after_hash != member.after_hash
            || after_mode != member.after_mode
            || (*new_snapshot == 1) != member.newly_captured_snapshot
        {
            return Err(StoreError::InvalidProjectMutation);
        }
    }
    Ok(())
}

fn parse_optional_hash(hash: Option<String>) -> Result<Option<ContentHash>, StoreError> {
    hash.map(|value| {
        ContentHash::new(value)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
    })
    .transpose()
}
