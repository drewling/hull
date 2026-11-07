use super::{
    ContentHash, MAX_BEFORE_IMAGE_BYTES_PER_FILE, MAX_ROUNDS_PER_SEAT, OptionalExtension,
    OwnerFence, ProjectId, ProjectMutationAfterImage, ProjectMutationCapture, ProjectMutationRound,
    ProjectMutationSnapshot, ProjectRelativePath, RunId, SeatId, Store, StoreError,
    TransactionBehavior, checked_round, fs, hash_file, params, project_paths,
    prune_old_mutation_snapshots, read_before_image, read_project_mutation_snapshots,
    validate_seat,
};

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
