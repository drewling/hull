use hull_core::{ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunId, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;

// Seat identity is validated through the active owner fence and run, not a seats-row foreign key:
// older valid tasks can have a queue owner before a seat record is materialized.

use crate::{Store, StoreError, staged_write};

const MAX_ROUNDS_PER_SEAT: i64 = 50;
const MAX_BEFORE_IMAGE_BYTES_PER_SEAT: i64 = 256 * 1024 * 1024;
const MAX_BEFORE_IMAGE_BYTES_PER_FILE: u64 = 8 * 1024 * 1024;

/// Snapshot lifecycle. Undo must ignore `Pending` rows because their file installation was not
/// confirmed. Retention is per seat across all projects in this Store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectMutationSnapshotState {
    Pending,
    Installed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationCapture {
    pub observed_hash: Option<ContentHash>,
    /// Permission mode observed at this capture call, independent of the round's retained Undo image.
    pub observed_mode: Option<u32>,
    pub newly_captured: bool,
    pub snapshot_available: bool,
    /// The staged write must atomically make this round unavailable if it installs.
    pub undo_unavailable_on_install: bool,
}

/// Identity and root binding for a retained mutation round, ordered newest first by Store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationRound {
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub tool_round: u64,
    pub root_identity: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationSnapshot {
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub tool_round: u64,
    pub root_identity: String,
    pub path: ProjectRelativePath,
    pub before_exists: bool,
    pub before_bytes: Option<Vec<u8>>,
    /// Unix permission bits captured with the before-image, when available.
    pub before_mode: Option<u32>,
    pub before_hash: Option<ContentHash>,
    pub after_hash: Option<ContentHash>,
    pub state: ProjectMutationSnapshotState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationAfterImage {
    pub path: ProjectRelativePath,
    /// `None` records that the installed operation deleted the file.
    pub after_hash: Option<ContentHash>,
}

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 25 {
        return Ok(());
    }
    if version != 24 {
        return Err(StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_mutation_history(
             seat_id TEXT PRIMARY KEY,
             has_evicted_history INTEGER NOT NULL CHECK(has_evicted_history IN (0,1))
         );
         CREATE TABLE IF NOT EXISTS project_mutation_rounds(
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
             seat_id TEXT NOT NULL,
             run_id TEXT NOT NULL,
             tool_round INTEGER NOT NULL CHECK(tool_round > 0),
             root_identity TEXT NOT NULL,
             state TEXT NOT NULL CHECK(state IN ('available','unavailable')) DEFAULT 'available',
             UNIQUE(project_id,run_id,tool_round),
             FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id)
         );
         CREATE INDEX IF NOT EXISTS project_mutation_rounds_by_seat ON project_mutation_rounds(seat_id,id);
         CREATE TABLE IF NOT EXISTS project_mutation_snapshots(
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             round_id INTEGER NOT NULL REFERENCES project_mutation_rounds(id) ON DELETE CASCADE,
             path TEXT NOT NULL,
             before_exists INTEGER NOT NULL CHECK(before_exists IN (0,1)),
             before_bytes BLOB,
             before_hash TEXT,
             after_hash TEXT,
             state TEXT NOT NULL CHECK(state IN ('pending','installed')) DEFAULT 'pending',
             UNIQUE(round_id,path),
             CHECK((before_exists=1 AND before_bytes IS NOT NULL AND before_hash IS NOT NULL)
                   OR (before_exists=0 AND before_bytes IS NULL AND before_hash IS NULL))
         );
         CREATE INDEX IF NOT EXISTS project_mutation_snapshots_by_round ON project_mutation_snapshots(round_id,id);
         PRAGMA user_version=25;",
    )?;
    transaction.commit()?;
    Ok(())
}

impl Store {
    /// Lists retained, available mutation rounds for an explicit local user undo request.
    ///
    /// # Errors
    /// Returns an error if the project is unknown, a stored identity is malformed, or SQLite
    /// cannot read the history.
    pub fn project_mutation_rounds_for_undo(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ProjectMutationRound>, StoreError> {
        self.with_connection(|connection| {
            let project_exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let mut statement = connection.prepare(
                "SELECT run_id,tool_round,root_identity
                   FROM project_mutation_rounds r
                  WHERE project_id=?1 AND seat_id=?2 AND state='available'
                    AND EXISTS(SELECT 1 FROM project_mutation_snapshots s
                                WHERE s.round_id=r.id AND s.state='installed')
                  ORDER BY r.id DESC LIMIT ?3",
            )?;
            let rows = statement.query_map(
                params![project.to_string(), seat.to_string(), MAX_ROUNDS_PER_SEAT],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?;
            let mut rounds = Vec::new();
            for row in rows {
                let (run, tool_round, root_identity) = row?;
                rounds.push(ProjectMutationRound {
                    project,
                    seat,
                    run: crate::parse_id(&run)?,
                    tool_round: u64::try_from(tool_round).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    root_identity,
                });
            }
            Ok(rounds)
        })
    }

    /// Returns the number of installed snapshots in one retained round using SQLite row metadata.
    /// This avoids loading any saved file before-images just to show whether Undo is available.
    ///
    /// # Errors
    /// Returns an error if the project/run/seat tuple does not match, the stored identity is
    /// malformed, or SQLite cannot read the round.
    pub fn project_mutation_snapshot_count_for_undo(
        &self,
        round: &ProjectMutationRound,
    ) -> Result<usize, StoreError> {
        checked_round(round.tool_round)?;
        self.with_connection(|connection| {
            let owner: Option<(String, String)> = connection
                .query_row(
                    "SELECT project_id,owner_seat FROM runs WHERE id=?1",
                    [round.run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run_project, run_owner)) = owner else {
                return Err(StoreError::RunNotFound);
            };
            if run_project != round.project.to_string() {
                return Err(StoreError::ProjectNotFound);
            }
            if run_owner != round.seat.to_string() {
                return Err(StoreError::WrongOwner);
            }
            let count: i64 = connection.query_row(
                "SELECT COUNT(*)
                   FROM project_mutation_snapshots s
                   JOIN project_mutation_rounds r ON r.id=s.round_id
                  WHERE r.project_id=?1 AND r.seat_id=?2 AND r.run_id=?3
                    AND r.tool_round=?4 AND r.state='available' AND s.state='installed'",
                params![
                    round.project.to_string(),
                    round.seat.to_string(),
                    round.run.to_string(),
                    checked_round(round.tool_round)?
                ],
                |row| row.get(0),
            )?;
            usize::try_from(count)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
        })
    }

    /// Reads one retained round for an explicit local user undo request.
    ///
    /// # Errors
    /// Returns an error if the project/run/seat tuple does not match, stored rows are malformed,
    /// or SQLite cannot read the snapshots.
    pub fn project_mutation_snapshots_for_undo(
        &self,
        round: &ProjectMutationRound,
    ) -> Result<Vec<ProjectMutationSnapshot>, StoreError> {
        let checked_round = checked_round(round.tool_round)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let owner: Option<(String, String)> = transaction
                .query_row(
                    "SELECT project_id,owner_seat FROM runs WHERE id=?1",
                    [round.run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run_project, run_owner)) = owner else {
                return Err(StoreError::RunNotFound);
            };
            if run_project != round.project.to_string() {
                return Err(StoreError::ProjectNotFound);
            }
            if run_owner != round.seat.to_string() {
                return Err(StoreError::WrongOwner);
            }
            let snapshots = read_project_mutation_snapshots(
                &transaction,
                round.project,
                round.run,
                round.seat,
                round.tool_round,
                checked_round,
            )?;
            transaction.commit()?;
            Ok(snapshots)
        })
    }

    /// Reads the captured before-images for one project turn in deterministic path order.
    ///
    /// # Errors
    /// Returns an error if the run was not authored by the supplied fenced seat or stored rows
    /// are malformed. The run may be terminal so a later undo command can inspect its history.
    pub fn project_mutation_snapshots(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        fence: OwnerFence,
    ) -> Result<Vec<ProjectMutationSnapshot>, StoreError> {
        let round = checked_round(tool_round)?;
        validate_seat(seat, fence)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::validate_fence(&transaction, fence)?;
            let owner: Option<(String, String)> = transaction
                .query_row(
                    "SELECT project_id,owner_seat FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run_project, run_owner)) = owner else {
                return Err(StoreError::RunNotFound);
            };
            if run_project != project.to_string() {
                return Err(StoreError::ProjectNotFound);
            }
            if run_owner != seat.to_string() {
                return Err(StoreError::WrongOwner);
            }
            let snapshots = read_project_mutation_snapshots(
                &transaction,
                project,
                run,
                seat,
                tool_round,
                round,
            )?;
            transaction.commit()?;
            Ok(snapshots)
        })
    }

    /// Reports whether this seat has lost any older snapshot to the bounded retention policy.
    /// This marker is per seat across all projects and remains bounded to one row.
    ///
    /// # Errors
    /// Returns an error if the supplied owner fence is stale or the database cannot be read.
    pub fn project_mutation_history_evicted(
        &self,
        seat: SeatId,
        fence: OwnerFence,
    ) -> Result<bool, StoreError> {
        validate_seat(seat, fence)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::validate_fence(&transaction, fence)?;
            let evicted = transaction
                .query_row(
                    "SELECT has_evicted_history FROM project_mutation_history WHERE seat_id=?1",
                    [seat.to_string()],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            transaction.commit()?;
            Ok(evicted)
        })
    }

    /// Saves the first before-image for this path in a one-based tool round.
    ///
    /// The file is read only after canonical root and symlink-safe relative-path validation. The
    /// returned observed hash can be used as the staged write's expected hash. If retention cannot
    /// keep the current round, the round is marked unavailable and the mutation may still proceed.
    ///
    /// # Errors
    /// Returns an error if the owner/run is invalid, the root or path is unsafe, or persistence fails.
    #[allow(
        clippy::too_many_arguments,
        reason = "The capture boundary receives distinct project, run, actor, path, and fence values needed for authorization and snapshot identity."
    )]
    #[allow(
        clippy::too_many_lines,
        reason = "Filesystem observation and the atomic round-retention transaction together decide whether this exact before-image is safely undoable."
    )]
    pub fn capture_project_mutation_before(
        &self,
        project_root: impl AsRef<std::path::Path>,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        path: &ProjectRelativePath,
        fence: OwnerFence,
    ) -> Result<ProjectMutationCapture, StoreError> {
        validate_seat(seat, fence)?;
        let root = staged_write::canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let target = staged_write::checked_target_path(&root, path, false)?;
        let (before_exists, before_bytes, before_mode, observed_hash, before_image_too_large) =
            match fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                    return Err(StoreError::InvalidStagedWritePath);
                }
                Ok(metadata) if metadata.len() > MAX_BEFORE_IMAGE_BYTES_PER_FILE => (
                    true,
                    None,
                    mode_from_metadata(&metadata),
                    Some(hash_file(&target)?),
                    true,
                ),
                Ok(metadata) => match read_before_image(&target) {
                    Ok(bytes) => {
                        let hash = ContentHash::sha256(&bytes);
                        (
                            true,
                            Some(bytes),
                            mode_from_metadata(&metadata),
                            Some(hash),
                            false,
                        )
                    }
                    Err(StoreError::ProjectMutationFileTooLarge) => (
                        true,
                        None,
                        mode_from_metadata(&metadata),
                        Some(hash_file(&target)?),
                        true,
                    ),
                    Err(error) => return Err(error),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    (false, None, None, None, false)
                }
                Err(error) => return Err(error.into()),
            };
        let round = checked_round(tool_round)?;
        let (newly_captured, snapshot_available, undo_unavailable_on_install) = self
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                crate::validate_fence(&transaction, fence)?;
                crate::validate_run_owner(&transaction, run, project, fence)?;

                let existing_round: Option<(i64, String, String)> = transaction
                    .query_row(
                        "SELECT id,root_identity,state FROM project_mutation_rounds
                      WHERE project_id=?1 AND run_id=?2 AND tool_round=?3",
                        params![project.to_string(), run.to_string(), round],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let round_id = match existing_round {
                    Some((_id, existing_root, state)) if state == "unavailable" => {
                        if existing_root != root_identity {
                            return Err(StoreError::InvalidProjectMutation);
                        }
                        transaction.commit()?;
                        return Ok((false, false, false));
                    }
                    Some((id, existing_root, _state)) => {
                        if existing_root != root_identity {
                            return Err(StoreError::InvalidProjectMutation);
                        }
                        id
                    }
                    None => {
                        transaction.execute(
                            "INSERT INTO project_mutation_rounds
                             (project_id,seat_id,run_id,tool_round,root_identity)
                         VALUES(?1,?2,?3,?4,?5)",
                            params![
                                project.to_string(),
                                seat.to_string(),
                                run.to_string(),
                                round,
                                root_identity
                            ],
                        )?;
                        transaction.last_insert_rowid()
                    }
                };

                let (newly_captured, snapshot_available, undo_unavailable_on_install) =
                    if before_image_too_large {
                        let existing_path: bool = transaction.query_row(
                            "SELECT EXISTS(SELECT 1 FROM project_mutation_snapshots
                                    WHERE round_id=?1 AND path=?2)",
                            params![round_id, path.as_str()],
                            |row| row.get(0),
                        )?;
                        if existing_path {
                            (false, true, false)
                        } else {
                            // Capturing is only an observation. Do not discard earlier undo state until
                            // the corresponding staged write has actually installed.
                            (false, false, true)
                        }
                    } else {
                        let existing_path: bool = transaction.query_row(
                            "SELECT EXISTS(SELECT 1 FROM project_mutation_snapshots
                                    WHERE round_id=?1 AND path=?2)",
                            params![round_id, path.as_str()],
                            |row| row.get(0),
                        )?;
                        if existing_path {
                            transaction.commit()?;
                            return Ok((false, true, false));
                        }
                        transaction.execute(
                            "INSERT INTO project_mutation_snapshots
                         (round_id,path,before_exists,before_bytes,before_mode,before_hash)
                     VALUES(?1,?2,?3,?4,?5,?6)",
                            params![
                                round_id,
                                path.as_str(),
                                before_exists,
                                before_bytes,
                                before_mode.map(i64::from),
                                observed_hash.as_ref().map(ContentHash::as_str),
                            ],
                        )?;

                        prune_old_mutation_snapshots(&transaction, seat, round_id)?;
                        let state: String = transaction.query_row(
                            "SELECT state FROM project_mutation_rounds WHERE id=?1",
                            [round_id],
                            |row| row.get(0),
                        )?;
                        (true, state == "available", false)
                    };
                transaction.commit()?;
                Ok((
                    newly_captured,
                    snapshot_available,
                    undo_unavailable_on_install,
                ))
            })?;
        Ok(ProjectMutationCapture {
            observed_hash,
            observed_mode: before_mode,
            newly_captured,
            snapshot_available,
            undo_unavailable_on_install,
        })
    }

    /// Marks a captured before-image as installed after the staged write settles successfully.
    ///
    /// # Errors
    /// Returns an error if the owner/run is invalid, the snapshot does not exist, or persistence fails.
    #[allow(
        clippy::too_many_arguments,
        reason = "The snapshot completion boundary validates distinct command, mutation, file, and owner-fence identities."
    )]
    pub fn complete_project_mutation_snapshot(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        path: &ProjectRelativePath,
        after_hash: &ContentHash,
        fence: OwnerFence,
    ) -> Result<(), StoreError> {
        self.complete_project_mutation_snapshots(
            project,
            run,
            seat,
            tool_round,
            &[ProjectMutationAfterImage {
                path: path.clone(),
                after_hash: Some(after_hash.clone()),
            }],
            fence,
        )
    }

    /// Marks a batch of installed file states in one Store transaction. A missing after hash
    /// represents a successfully deleted file. If any path lacks a pending before-image, no path
    /// in the batch is marked installed.
    ///
    /// # Errors
    /// Returns an error if the owner/run is invalid, any snapshot is missing, or persistence fails.
    #[allow(
        clippy::too_many_arguments,
        reason = "The batch completion boundary validates each snapshot against its command and owner-fence identity."
    )]
    pub fn complete_project_mutation_snapshots(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        after_images: &[ProjectMutationAfterImage],
        fence: OwnerFence,
    ) -> Result<(), StoreError> {
        let round = checked_round(tool_round)?;
        validate_seat(seat, fence)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_fence(&transaction, fence)?;
            crate::validate_run_owner(&transaction, run, project, fence)?;
            if after_images.is_empty() {
                return Err(StoreError::InvalidProjectMutation);
            }
            for image in after_images {
                let changed = transaction.execute(
                    "UPDATE project_mutation_snapshots SET after_hash=?1,state='installed'
                       WHERE round_id=(SELECT id FROM project_mutation_rounds
                                        WHERE project_id=?2 AND seat_id=?3 AND run_id=?4 AND tool_round=?5)
                         AND path=?6",
                    params![
                        image.after_hash.as_ref().map(ContentHash::as_str),
                        project.to_string(),
                        seat.to_string(),
                        run.to_string(),
                        round,
                        image.path.as_str(),
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::InvalidProjectMutation);
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes a newly-created pending before-image if its staged write did not install.
    ///
    /// # Errors
    /// Returns an error if the owner/run is invalid or persistence fails.
    #[allow(
        clippy::too_many_arguments,
        reason = "Discard validates distinct mutation, command, project, and owner-fence identities before changing state."
    )]
    pub fn discard_project_mutation_capture(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        path: &ProjectRelativePath,
        fence: OwnerFence,
    ) -> Result<(), StoreError> {
        let round = checked_round(tool_round)?;
        validate_seat(seat, fence)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_fence(&transaction, fence)?;
            crate::validate_run_owner(&transaction, run, project, fence)?;
            let round_id: Option<i64> = transaction
                .query_row(
                    "SELECT id FROM project_mutation_rounds
                      WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4
                        AND state='available' AND patch_state IS NULL AND patch_member_count IS NULL",
                    params![
                        project.to_string(),
                        seat.to_string(),
                        run.to_string(),
                        round
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(round_id) = round_id {
                transaction.execute(
                    "DELETE FROM project_mutation_snapshots
                      WHERE round_id=?1 AND path=?2 AND state='pending'",
                    params![round_id, path.as_str()],
                )?;
                let has_paths: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_mutation_snapshots WHERE round_id=?1)",
                    [round_id],
                    |row| row.get(0),
                )?;
                if !has_paths {
                    transaction.execute(
                        "DELETE FROM project_mutation_rounds WHERE id=?1",
                        [round_id],
                    )?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

fn hash_file(path: &std::path::Path) -> Result<ContentHash, StoreError> {
    const HEX: &[u8] = b"0123456789abcdef";

    let mut file = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    ContentHash::new(hex).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)] // The non-Unix counterpart cannot capture a permission mode.
pub(super) fn mode_from_metadata(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;

    Some(metadata.mode() & 0o7777)
}

#[cfg(not(unix))]
pub(super) fn mode_from_metadata(_metadata: &fs::Metadata) -> Option<u32> {
    None
}

fn read_before_image(path: &std::path::Path) -> Result<Vec<u8>, StoreError> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BEFORE_IMAGE_BYTES_PER_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BEFORE_IMAGE_BYTES_PER_FILE {
        return Err(StoreError::ProjectMutationFileTooLarge);
    }
    Ok(bytes)
}

fn prune_old_mutation_snapshots(
    transaction: &rusqlite::Transaction<'_>,
    seat: SeatId,
    current_round_id: i64,
) -> Result<(), StoreError> {
    loop {
        let round_count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM project_mutation_rounds WHERE seat_id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )?;
        let byte_count: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(length(s.before_bytes)),0)
               FROM project_mutation_snapshots s
               JOIN project_mutation_rounds r ON r.id=s.round_id
              WHERE r.seat_id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )?;
        if round_count <= MAX_ROUNDS_PER_SEAT && byte_count <= MAX_BEFORE_IMAGE_BYTES_PER_SEAT {
            return Ok(());
        }

        let oldest: Option<i64> = transaction
            .query_row(
                "SELECT id FROM project_mutation_rounds
                  WHERE seat_id=?1 AND id<>?2 ORDER BY id LIMIT 1",
                params![seat.to_string(), current_round_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(oldest) = oldest {
            transaction.execute("DELETE FROM project_mutation_rounds WHERE id=?1", [oldest])?;
            mark_history_evicted(transaction, seat)?;
            continue;
        }

        // The current round alone exceeds retention. Keep the write usable, but make its missing
        // undo history explicit and suppress any later partial snapshots in this same round.
        transaction.execute(
            "DELETE FROM project_mutation_snapshots WHERE round_id=?1",
            [current_round_id],
        )?;
        transaction.execute(
            "UPDATE project_mutation_rounds SET state='unavailable' WHERE id=?1",
            [current_round_id],
        )?;
        mark_history_evicted(transaction, seat)?;
        return Ok(());
    }
}

fn read_project_mutation_snapshots(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    run: RunId,
    seat: SeatId,
    tool_round: u64,
    round: i64,
) -> Result<Vec<ProjectMutationSnapshot>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT r.root_identity,s.path,s.before_exists,s.before_bytes,s.before_mode,s.before_hash,
                s.after_hash,s.state
           FROM project_mutation_rounds r
           JOIN project_mutation_snapshots s ON s.round_id=r.id
          WHERE r.project_id=?1 AND r.seat_id=?2 AND r.run_id=?3 AND r.tool_round=?4
          ORDER BY s.path",
    )?;
    let rows = statement.query_map(
        params![
            project.to_string(),
            seat.to_string(),
            run.to_string(),
            round
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
            ))
        },
    )?;
    let mut snapshots = Vec::new();
    for row in rows {
        let (
            root_identity,
            raw_path,
            before_exists,
            before_bytes,
            before_mode,
            before_hash,
            after_hash,
            state,
        ) = row?;
        let path = ProjectRelativePath::new(raw_path)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let before_hash = before_hash
            .map(ContentHash::new)
            .transpose()
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let after_hash = after_hash
            .map(ContentHash::new)
            .transpose()
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let before_mode = before_mode
            .map(|mode| {
                u32::try_from(mode)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .transpose()?;
        let state = match state.as_str() {
            "pending" => ProjectMutationSnapshotState::Pending,
            "installed" => ProjectMutationSnapshotState::Installed,
            _ => return Err(StoreError::MalformedRecord),
        };
        if before_exists != before_bytes.is_some()
            || before_exists != before_hash.is_some()
            || (!before_exists && before_mode.is_some())
            || before_mode.is_some_and(|mode| mode > 0o7777)
        {
            return Err(StoreError::MalformedRecord);
        }
        snapshots.push(ProjectMutationSnapshot {
            project,
            seat,
            run,
            tool_round,
            root_identity,
            path,
            before_exists,
            before_bytes,
            before_mode,
            before_hash,
            after_hash,
            state,
        });
    }
    Ok(snapshots)
}

fn mark_history_evicted(
    transaction: &rusqlite::Transaction<'_>,
    seat: SeatId,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO project_mutation_history(seat_id,has_evicted_history) VALUES(?1,1)
         ON CONFLICT(seat_id) DO UPDATE SET has_evicted_history=1",
        [seat.to_string()],
    )?;
    Ok(())
}

fn checked_round(tool_round: u64) -> Result<i64, StoreError> {
    if tool_round == 0 {
        return Err(StoreError::InvalidProjectMutation);
    }
    i64::try_from(tool_round)
        .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))
}

fn validate_seat(seat: SeatId, fence: OwnerFence) -> Result<(), StoreError> {
    if fence.seat != seat {
        return Err(StoreError::InvalidProjectMutation);
    }
    Ok(())
}
