use hull_core::{ContentHash, OwnerFence, ProjectId, ProjectRelativePath, RunId, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

// Seat identity is validated through the active owner fence and run, not a seats-row foreign key:
// older valid tasks can have a queue owner before a seat record is materialized.

use crate::{PortableDefinitionEntity, PortableSourceReference, Store, StoreError, project_paths};

const MAX_ROUNDS_PER_SEAT: i64 = 50;
const MAX_BEFORE_IMAGE_BYTES_PER_SEAT: i64 = 256 * 1024 * 1024;
const MAX_BEFORE_IMAGE_BYTES_PER_FILE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
}

/// Replaces or removes one project file after checking its observed content hash.
///
/// # Errors
/// Returns `InvalidPath` for an invalid project path, `Conflict` when the observed hash differs,
/// or `Io` when reading, replacing, or removing the file fails.
pub fn atomic_replace_project_file<R: Read>(
    root: &Path,
    path: &ProjectRelativePath,
    expected_hash: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let root = project_paths::canonical_project_root(root)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let create_parent = after.is_some();
    let target = project_paths::checked_target_path(&root, path, create_parent)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let current_hash = hash_project_file(&target)?;
    if current_hash.as_ref() != expected_hash {
        return Err(ProjectFileWriteError::Conflict);
    }

    let Some(mut after) = after else {
        if current_hash.is_none() {
            return Ok(None);
        }
        fs::remove_file(&target).map_err(|_| ProjectFileWriteError::Io)?;
        return Ok(None);
    };
    let parent = target.parent().ok_or(ProjectFileWriteError::InvalidPath)?;
    let permissions = fs::metadata(&target)
        .ok()
        .map(|metadata| metadata.permissions());
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o666));
    let mut temporary = builder
        .tempfile_in(parent)
        .map_err(|_| ProjectFileWriteError::Io)?;
    io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(temporary.path(), permissions)
            .map_err(|_| ProjectFileWriteError::Io)?;
    }
    let after_hash = hash_project_file(temporary.path())?.ok_or(ProjectFileWriteError::Io)?;
    temporary
        .persist(&target)
        .map_err(|_| ProjectFileWriteError::Io)?;
    Ok(Some(after_hash))
}

fn hash_project_file(path: &Path) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ProjectFileWriteError::Io),
    };
    if !file
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?
        .is_file()
    {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| ProjectFileWriteError::Io)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        hex.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
        hex.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
    }
    Ok(Some(
        ContentHash::new(hex).map_err(|_| ProjectFileWriteError::Io)?,
    ))
}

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
    pub newly_captured: bool,
    pub snapshot_available: bool,
    /// An atomic replacement must make this round unavailable if it installs.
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

/// Input for the lead seat's fixed-path portable instruction update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaceLeadSeatInstruction {
    pub project_root: PathBuf,
    pub project: ProjectId,
    pub run: RunId,
    pub expected_source: PortableSourceReference,
    pub before_bytes: Vec<u8>,
    pub bytes: Vec<u8>,
    pub fence: OwnerFence,
    pub tool_round: u64,
    pub snapshot_available: bool,
}

impl Store {
    /// Compares the portable source before installation, atomically replaces its file, then
    /// commits the new source hash and undo state. A Store failure after the file replacement is
    /// reported to the caller as an uncertain outcome; the filesystem and SQLite cannot commit as
    /// one transaction.
    ///
    /// # Errors
    /// Returns an error when ownership, source revision, mutation snapshot state, file access, or
    /// SQLite persistence validation fails. If metadata persistence fails after file installation,
    /// the method attempts a hash-checked restore and reports an IO error if that restore fails.
    #[allow(clippy::too_many_lines)] // The ordered source-CAS, file-replace, and metadata-compensation flow stays together.
    pub fn replace_lead_seat_instruction(
        &self,
        input: ReplaceLeadSeatInstruction,
    ) -> Result<ContentHash, StoreError> {
        let PortableDefinitionEntity::Seat(seat) = input.expected_source.entity else {
            return Err(StoreError::InvalidProjectDefinition);
        };
        let source = input.expected_source.source;
        if ContentHash::sha256(&input.before_bytes) != source.content_hash {
            return Err(StoreError::SourceRevisionChanged);
        }
        let root = project_paths::canonical_project_root(&input.project_root)?;
        let root_identity = root.to_string_lossy().into_owned();
        let round = checked_round(input.tool_round)?;
        validate_seat(seat, input.fence)?;

        // Validate ownership and CAS before touching the file. The file replacement and the
        // following Store commit cannot be one transaction, so a commit failure triggers a
        // compare-and-set compensation using the validated before-image.
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_fence(&transaction, input.fence)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.fence)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            let round_state: Option<(String, String)> = transaction
                .query_row(
                    "SELECT state,root_identity FROM project_mutation_rounds
                      WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4",
                    params![
                        input.project.to_string(),
                        seat.to_string(),
                        input.run.to_string(),
                        round
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((_, captured_root)) = round_state else {
                return Err(StoreError::InvalidProjectMutation);
            };
            if captured_root != root_identity {
                return Err(StoreError::InvalidProjectMutation);
            }
            if input.snapshot_available {
                let retained: bool = transaction.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM project_mutation_snapshots s
                         JOIN project_mutation_rounds r ON r.id=s.round_id
                         WHERE r.project_id=?1 AND r.seat_id=?2 AND r.run_id=?3
                           AND r.tool_round=?4 AND s.path=?5
                           AND s.state IN ('pending','installed')
                     )",
                    params![
                        input.project.to_string(),
                        seat.to_string(),
                        input.run.to_string(),
                        round,
                        source.path.as_str()
                    ],
                    |row| row.get(0),
                )?;
                if !retained {
                    return Err(StoreError::InvalidProjectMutation);
                }
            }
            transaction.commit()?;
            Ok(())
        })?;

        let after_hash = atomic_replace_project_file(
            &root,
            &source.path,
            Some(&source.content_hash),
            Some(std::io::Cursor::new(input.bytes.as_slice())),
        )
        .map_err(|error| match error {
            ProjectFileWriteError::Conflict => StoreError::SourceRevisionChanged,
            ProjectFileWriteError::InvalidPath => StoreError::InvalidProjectFilePath,
            ProjectFileWriteError::Io => StoreError::Io(std::io::Error::other(
                "portable instruction atomic replacement failed",
            )),
        })?
        .ok_or(StoreError::InvalidProjectMutation)?;

        let metadata = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_fence(&transaction, input.fence)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.fence)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            let updated = transaction.execute(
                "UPDATE portable_definition_sources SET content_hash=?4
                  WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2
                    AND path=?3 AND content_hash=?5",
                params![
                    input.project.to_string(),
                    seat.to_string(),
                    source.path.as_str(),
                    after_hash.as_str(),
                    source.content_hash.as_str(),
                ],
            )?;
            if updated != 1 {
                return Err(StoreError::SourceRevisionChanged);
            }

            // Portable instruction updates intentionally invalidate undo for this round. The
            // source definition is shared portable state, not an ordinary project-file edit.
            transaction.execute(
                "UPDATE project_mutation_rounds SET state='unavailable'
                  WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4
                    AND state='available'",
                params![input.project.to_string(), seat.to_string(), input.run.to_string(), round],
            )?;
            transaction.execute(
                "DELETE FROM project_mutation_snapshots
                  WHERE round_id=(SELECT id FROM project_mutation_rounds
                                   WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4)",
                params![input.project.to_string(), seat.to_string(), input.run.to_string(), round],
            )?;
            transaction.commit()?;
            Ok(())
        });

        if let Err(error) = metadata {
            let restored = atomic_replace_project_file(
                &root,
                &source.path,
                Some(&after_hash),
                Some(std::io::Cursor::new(input.before_bytes.as_slice())),
            );
            if !matches!(restored, Ok(Some(ref hash)) if hash == &source.content_hash) {
                return Err(StoreError::Io(std::io::Error::other(
                    "portable instruction metadata failed and the file could not be safely restored",
                )));
            }
            return Err(error);
        }

        Ok(after_hash)
    }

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

    /// Saves the first before-image for this path in a one-based tool round.
    ///
    /// The file is read only after canonical root and symlink-safe relative-path validation. The
    /// returned observed hash can be used as the replacement's expected hash. If retention cannot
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
        let root = project_paths::canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let target = project_paths::checked_target_path(&root, path, false)?;
        let (before_exists, before_bytes, observed_hash, before_image_too_large) =
            match fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                    return Err(StoreError::InvalidProjectFilePath);
                }
                Ok(metadata) if metadata.len() > MAX_BEFORE_IMAGE_BYTES_PER_FILE => {
                    (true, None, Some(hash_file(&target)?), true)
                }
                Ok(_) => match read_before_image(&target) {
                    Ok(bytes) => {
                        let hash = ContentHash::sha256(&bytes);
                        (true, Some(bytes), Some(hash), false)
                    }
                    Err(StoreError::ProjectMutationFileTooLarge) => {
                        (true, None, Some(hash_file(&target)?), true)
                    }
                    Err(error) => return Err(error),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    (false, None, None, false)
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
                            // the corresponding atomic replacement has actually installed.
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
                         (round_id,path,before_exists,before_bytes,before_hash)
                     VALUES(?1,?2,?3,?4,?5)",
                            params![
                                round_id,
                                path.as_str(),
                                before_exists,
                                before_bytes,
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
            newly_captured,
            snapshot_available,
            undo_unavailable_on_install,
        })
    }

    /// Marks a captured before-image as installed after the atomic replacement succeeds.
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

    /// Marks a mutation round unavailable after an installed write had no retainable before-image.
    ///
    /// # Errors
    /// Returns an error if the run is no longer owned, the mutation round is invalid, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_project_mutation_undo_unavailable(
        &self,
        project: ProjectId,
        run: RunId,
        seat: SeatId,
        tool_round: u64,
        fence: OwnerFence,
    ) -> Result<(), StoreError> {
        let round = checked_round(tool_round)?;
        validate_seat(seat, fence)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_fence(&transaction, fence)?;
            crate::validate_run_owner(&transaction, run, project, fence)?;
            let changed = transaction.execute(
                "UPDATE project_mutation_rounds SET state='unavailable'
                  WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4
                    AND state='available'",
                params![project.to_string(), seat.to_string(), run.to_string(), round],
            )?;
            if changed != 1 {
                return Err(StoreError::InvalidProjectMutation);
            }
            transaction.execute(
                "DELETE FROM project_mutation_snapshots
                  WHERE round_id=(SELECT id FROM project_mutation_rounds
                                   WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4)",
                params![project.to_string(), seat.to_string(), run.to_string(), round],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes a newly-created pending before-image if its atomic replacement did not install.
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
                        AND state='available'",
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

fn validate_portable_source(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    path: &ProjectRelativePath,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    let current: Option<(String, String)> = transaction
        .query_row(
            "SELECT path,content_hash FROM portable_definition_sources
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((current_path, current_hash))
            if current_path == path.as_str() && current_hash == expected_hash.as_str() =>
        {
            Ok(())
        }
        _ => Err(StoreError::SourceRevisionChanged),
    }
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
        "SELECT r.root_identity,s.path,s.before_exists,s.before_bytes,s.before_hash,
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
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
            ))
        },
    )?;
    let mut snapshots = Vec::new();
    for row in rows {
        let (root_identity, raw_path, before_exists, before_bytes, before_hash, after_hash, state) =
            row?;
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
        let state = match state.as_str() {
            "pending" => ProjectMutationSnapshotState::Pending,
            "installed" => ProjectMutationSnapshotState::Installed,
            _ => return Err(StoreError::MalformedRecord),
        };
        if before_exists != before_bytes.is_some() || before_exists != before_hash.is_some() {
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
            before_hash,
            after_hash,
            state,
        });
    }
    Ok(snapshots)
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
