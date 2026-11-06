use super::{
    MAX_SEAT_VIEW_LIMIT, MAX_TRANSCRIPT_PAGE_BYTES, MAX_TRANSCRIPT_PAGE_LIMIT, ProjectId, SeatId,
    SeatViewSnapshot, Store, StoreError, TransactionBehavior, TranscriptCursor, TranscriptPage,
    TranscriptRecord, current_event_cursor, parse_id, seat_view_snapshot_in_transaction,
    validate_project_seat,
};
use rusqlite::{OptionalExtension, params};

impl Store {
    /// Returns the complete durable seat projection and event cursor from one `SQLite` snapshot.
    ///
    /// The snapshot is whole-or-error. Runtime-only control axes remain `Unknown` in this Store
    /// projection and must be filled from Runtime observations by the facade.
    ///
    /// # Errors
    /// Returns an error if the project is missing, the requested limit is invalid, or a persisted
    /// row cannot be decoded.
    pub fn seat_view_snapshot(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<SeatViewSnapshot, StoreError> {
        if limit == 0 || limit > MAX_SEAT_VIEW_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let snapshot = seat_view_snapshot_in_transaction(&transaction, project, limit)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Returns one bounded transcript page from a coherent `SQLite` snapshot.
    ///
    /// The first page freezes the run's current high-water sequence and project event cursor.
    /// Continuations preserve those values, so later commits do not shift the page boundary.
    /// `max_bytes` bounds serialized artifact-reference metadata; artifact bytes are loaded and
    /// verified separately by Runtime when rendering transcript content.
    ///
    /// # Errors
    /// Returns an error for invalid membership/cursor, a sequence gap, an over-limit page, or
    /// malformed persisted data.
    // Validate the frozen high-water cursor, bounded page, and continuation in one snapshot.
    #[allow(
        clippy::too_many_lines,
        reason = "This bounded transcript page validates membership, frozen cursors, sequence continuity, byte limits, and continuation within one SQLite snapshot."
    )]
    pub fn transcript_page(
        &self,
        project: ProjectId,
        run: hull_core::RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptPage, StoreError> {
        if limit == 0
            || limit > MAX_TRANSCRIPT_PAGE_LIMIT
            || max_bytes == 0
            || max_bytes > MAX_TRANSCRIPT_PAGE_BYTES
        {
            return Err(StoreError::LimitExceeded);
        }
        if after.is_some_and(|cursor| {
            cursor.project() != project
                || cursor.run() != run
                || cursor.after_sequence().is_none()
                || cursor
                    .after_sequence()
                    .is_some_and(|sequence| sequence > cursor.high_water_sequence())
        }) {
            return Err(StoreError::InvalidTranscriptCursor);
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let run_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(run_project) = run_project else {
                return Err(StoreError::RunNotFound);
            };
            if parse_id::<ProjectId>(&run_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }

            let current_cursor = current_event_cursor(&transaction, project)?;
            let latest_sequence: Option<i64> = transaction.query_row(
                "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let (snapshot_cursor, high_water_sequence, after_sequence) = match after {
                Some(cursor) => {
                    let high_water =
                        i64::try_from(cursor.high_water_sequence()).map_err(|source| {
                            StoreError::caused(StoreError::InvalidTranscriptCursor, source)
                        })?;
                    if cursor.snapshot_cursor() > current_cursor
                        || latest_sequence.is_none_or(|latest| latest < high_water)
                    {
                        return Err(StoreError::InvalidTranscriptCursor);
                    }
                    (
                        cursor.snapshot_cursor(),
                        Some(high_water),
                        cursor
                            .after_sequence()
                            .map(|sequence| {
                                i64::try_from(sequence).map_err(|source| {
                                    StoreError::caused(StoreError::InvalidTranscriptCursor, source)
                                })
                            })
                            .transpose()?,
                    )
                }
                None => (current_cursor, latest_sequence, None),
            };
            let Some(high_water) = high_water_sequence else {
                transaction.commit()?;
                return Ok(TranscriptPage {
                    project,
                    run,
                    snapshot_cursor,
                    high_water_sequence: None,
                    records: Vec::new(),
                    next_cursor: None,
                });
            };

            let mut statement = transaction.prepare(
                "SELECT t.sequence,t.artifact_json,
                        (SELECT json_extract(e.payload,'$.occurred_at')
                         FROM events e
                         WHERE e.project_id=?1
                           AND json_extract(e.payload,'$.event.kind')='transcript_committed'
                           AND json_extract(e.payload,'$.event.data.run')=t.run_id
                           AND json_extract(e.payload,'$.event.data.sequence')=t.sequence
                         ORDER BY e.cursor DESC LIMIT 1)
                 FROM transcripts t
                 WHERE t.run_id=?2 AND (?3 IS NULL OR t.sequence>?3) AND t.sequence<=?4
                 ORDER BY t.sequence LIMIT ?5",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    run.to_string(),
                    after_sequence,
                    high_water,
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )?;
            let mut records = Vec::with_capacity(limit.min(16));
            let mut serialized_bytes = 0usize;
            let mut has_more = false;
            let mut expected_sequence = after_sequence
                .map(|sequence| sequence.checked_add(1).ok_or(StoreError::TranscriptGap))
                .transpose()?;
            for row in rows {
                let (sequence, artifact_json, committed_at) = row?;
                if records.len() == limit {
                    has_more = true;
                    break;
                }
                match expected_sequence {
                    Some(expected) if sequence != expected => {
                        return Err(StoreError::TranscriptGap);
                    }
                    None if !(0..=1).contains(&sequence) => {
                        return Err(StoreError::TranscriptGap);
                    }
                    None | Some(_) => {}
                }
                let next_size = serialized_bytes
                    .checked_add(artifact_json.len())
                    .ok_or(StoreError::LimitExceeded)?;
                if next_size > max_bytes {
                    if records.is_empty() {
                        return Err(StoreError::LimitExceeded);
                    }
                    has_more = true;
                    break;
                }
                serialized_bytes = next_size;
                expected_sequence = Some(sequence.checked_add(1).ok_or(StoreError::TranscriptGap)?);
                records.push(TranscriptRecord {
                    run,
                    sequence: u64::try_from(sequence).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    artifact: serde_json::from_str(&artifact_json)?,
                    committed_at: crate::transcript::parse_transcript_committed_at(committed_at)?,
                });
            }
            let last_sequence = records
                .last()
                .map(|record| {
                    i64::try_from(record.sequence)
                        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
                })
                .transpose()?;
            let already_at_high_water = after_sequence == Some(high_water);
            if !has_more && last_sequence != Some(high_water) && !already_at_high_water {
                return Err(StoreError::TranscriptGap);
            }
            let next_cursor = if has_more {
                Some(TranscriptCursor::new(
                    project,
                    run,
                    last_sequence
                        .map(|sequence| {
                            u64::try_from(sequence).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })
                        })
                        .transpose()?,
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    snapshot_cursor,
                ))
            } else {
                None
            };
            drop(statement);
            transaction.commit()?;
            Ok(TranscriptPage {
                project,
                run,
                snapshot_cursor,
                high_water_sequence: Some(
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                ),
                records,
                next_cursor,
            })
        })
    }
}
