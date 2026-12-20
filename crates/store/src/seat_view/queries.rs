use super::{
    MAX_TRANSCRIPT_PAGE_BYTES, MAX_TRANSCRIPT_PAGE_LIMIT, ProjectId, SeatId, SeatViewSnapshot,
    Store, StoreError, TransactionBehavior, TranscriptCursor, TranscriptMessageBlock,
    TranscriptPage, UsageBy, UsageSubject, UsageTotals, escape_c0_and_del, parse_id,
    project_seat_view, seat_view_page_in_transaction,
};
use rusqlite::{OptionalExtension, params};

impl Store {
    /// Reads one durable project seat view without enumerating the roster.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the exact project/seat pair does not exist.
    pub fn seat_view(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<hull_core::SeatView, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let row: Option<(String, Option<String>, Option<String>, Option<String>)> = transaction
                .query_row(
                    "SELECT seats.name,seats.icon,pods.id,pods.name FROM seats LEFT JOIN pods ON pods.id=seats.pod_id WHERE seats.project_id=?1 AND seats.id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let (name, icon, pod_id, pod_name) =
                row.ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?;
            let pod = match (pod_id, pod_name) {
                (Some(id), Some(name)) => Some(hull_core::SeatPod {
                    id: parse_id(&id)?,
                    name: escape_c0_and_del(&name),
                }),
                _ => None,
            };
            let usage = crate::usage::usage_totals_in(&transaction, project, UsageBy::Seat, None)?
                .into_iter()
                .find(|totals| totals.subject == UsageSubject::Seat(seat))
                .unwrap_or(UsageTotals::empty(UsageSubject::Seat(seat)));
            let view = project_seat_view(&transaction, project, seat, (&name, icon), pod, usage)?;
            transaction.commit()?;
            Ok(view)
        })
    }

    pub fn seat_view_page(
        &self,
        project: ProjectId,
        after: Option<hull_core::ProjectSeatCursor>,
        limit: usize,
    ) -> Result<hull_core::SeatViewPage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let page = seat_view_page_in_transaction(&transaction, project, after.as_ref(), limit)?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Returns the complete durable seat projection from one `SQLite` snapshot.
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
        let page = self.seat_view_page(project, None, limit)?;
        if page.next_cursor.is_some() {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        Ok(page.snapshot)
    }

    /// Returns one bounded transcript page from a coherent `SQLite` snapshot.
    ///
    /// The first page freezes the run's current high-water sequence. Continuations preserve it,
    /// so later commits do not shift the page boundary.
    /// `max_bytes` bounds the serialized page. Oversized messages are returned as unverified JSON
    /// fragments; their final assembly uses memory proportional to the message. A fragment page
    /// requires at least 1048 bytes of budget.
    ///
    /// # Errors
    /// Returns an error for invalid membership/cursor, a sequence gap, an over-limit page, or
    /// malformed persisted data.
    // Validate the frozen high-water cursor, bounded page, and continuation in one snapshot.
    #[expect(
        clippy::too_many_lines,
        reason = "This bounded transcript page validates membership, frozen cursors, sequence continuity, byte limits, and continuation within one SQLite snapshot."
    )]
    pub fn transcript_page(
        &self,
        project: Option<ProjectId>,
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
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        if after.is_some_and(|cursor| {
            cursor.project() != project
                || cursor.run() != run
                || (cursor.after_sequence().is_none() && cursor.fragment().is_none())
                || cursor
                    .after_sequence()
                    .is_some_and(|sequence| sequence > cursor.high_water_sequence())
                || cursor.fragment().is_some_and(|fragment| {
                    fragment.sequence > cursor.high_water_sequence()
                        || cursor
                            .after_sequence()
                            .map_or(fragment.sequence > 1, |sequence| {
                                sequence.checked_add(1) != Some(fragment.sequence)
                            })
                        || fragment.offset == 0
                        || fragment.offset >= fragment.total_bytes
                })
        }) {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let membership: Option<(Option<String>, String)> = transaction
                .query_row(
                    "SELECT project_id,seat_id FROM runs WHERE id=?1",
                    [run.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((run_project, seat)) = membership else {
                return Err(StoreError::Run(crate::RunErrorKind::NotFound));
            };
            if run_project
                .as_deref()
                .map(parse_id::<ProjectId>)
                .transpose()?
                != project
            {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }

            super::validate_seat_scope(&transaction, project, parse_id(&seat)?)?;

            let latest_sequence: Option<i64> = transaction.query_row(
                "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1 AND NOT rewound",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let (high_water_sequence, after_sequence) = match after {
                Some(cursor) => {
                    let high_water =
                        i64::try_from(cursor.high_water_sequence()).map_err(|source| {
                            StoreError::caused(StoreError::Read(crate::ReadErrorKind::InvalidCursor), source)
                        })?;
                    if latest_sequence.is_none_or(|latest| latest < high_water) {
                        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
                    }
                    (
                        Some(high_water),
                        cursor
                            .after_sequence()
                            .map(|sequence| {
                                i64::try_from(sequence).map_err(|source| {
                                    StoreError::caused(StoreError::Read(crate::ReadErrorKind::InvalidCursor), source)
                                })
                            })
                            .transpose()?,
                    )
                }
                None => (latest_sequence, None),
            };
            let Some(high_water) = high_water_sequence else {
                let page = TranscriptPage {
                    project,
                    run,
                    high_water_sequence: None,
                    blocks: Vec::new(),
                    fragment: None,
                    next_cursor: None,
                };
                if serde_json::to_vec(&page)?.len() > max_bytes {
                    return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
                }
                transaction.commit()?;
                return Ok(page);
            };

            let mut statement = transaction.prepare(
                "SELECT t.id,t.sequence,t.message_id,octet_length(t.message_json),
                        CASE WHEN octet_length(t.message_json)<=?5 THEN t.message_json END,t.created_at
                 FROM transcripts t
                 WHERE t.run_id=?1 AND NOT t.rewound AND (?2 IS NULL OR t.sequence>?2) AND t.sequence<=?3
                 ORDER BY t.sequence LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    run.to_string(),
                    after_sequence,
                    high_water,
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?,
                    i64::try_from(max_bytes).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?, row.get::<_, Option<String>>(4)?, row.get::<_, String>(5)?,
                    ))
                },
            )?;
            let mut records = Vec::with_capacity(limit.min(16));
            let mut serialized_bytes = 0usize;
            let mut has_more = false;
            let mut fragment = None;
            let mut expected_sequence = after_sequence
                .map(|sequence| sequence.checked_add(1).ok_or(StoreError::Read(crate::ReadErrorKind::TranscriptGap)))
                .transpose()?;
            for row in rows {
                let (row_id, sequence, message_id, length, message_json, committed_at) = row?;
                if records.len() == limit {
                    has_more = true;
                    break;
                }
                match expected_sequence {
                    Some(expected) if sequence != expected => {
                        return Err(StoreError::Read(crate::ReadErrorKind::TranscriptGap));
                    }
                    None if !(0..=1).contains(&sequence) => {
                        return Err(StoreError::Read(crate::ReadErrorKind::TranscriptGap));
                    }
                    None | Some(_) => {}
                }
                let length = usize::try_from(length).map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
                // Reserve page/cursor metadata and per-record framing as well as the raw message.
                let next_size = serialized_bytes.checked_add(length).and_then(|size| size.checked_add(256)).ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
                let position = after.and_then(TranscriptCursor::fragment);
                if position.is_some() || next_size > max_bytes.saturating_sub(512) {
                    if !records.is_empty() {
                        has_more = true;
                        break;
                    }
                    let sequence = u64::try_from(sequence).map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
                    let message = parse_id(&message_id)?;
                    let total_bytes = u64::try_from(length).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
                    let position = position.unwrap_or(hull_core::TranscriptFragmentCursor {
                        sequence, message, offset: 0, total_bytes,
                    });
                    if position.sequence != sequence || position.message != message || position.total_bytes != total_bytes {
                        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
                    }
                    fragment = Some(super::transcript_fragments::read_fragment(
                        &transaction, row_id, position, crate::parse_timestamp(&committed_at)?, max_bytes,
                    )?);
                    break;
                }
                let message_json = message_json.ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
                serialized_bytes = next_size;
                expected_sequence = Some(sequence.checked_add(1).ok_or(StoreError::Read(crate::ReadErrorKind::TranscriptGap))?);
                records.push(TranscriptMessageBlock {
                    sequence: u64::try_from(sequence).map_err(|source| {
                        StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source)
                    })?,
                    message: serde_json::from_str(&message_json)?,
                    committed_at: Some(crate::parse_timestamp(&committed_at)?),
                });
            }
            let last_sequence = records
                .last()
                .map(|record| {
                    i64::try_from(record.sequence)
                        .map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))
                })
                .transpose()?;
            let already_at_high_water = after_sequence == Some(high_water);
            if fragment.is_none() && !has_more && last_sequence != Some(high_water) && !already_at_high_water {
                return Err(StoreError::Read(crate::ReadErrorKind::TranscriptGap));
            }
            let next_cursor = if let Some(part) = &fragment {
                let mut cursor = TranscriptCursor::new(
                    project, run,
                    after_sequence.map(|sequence| u64::try_from(sequence).map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))).transpose()?,
                    u64::try_from(high_water).map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?,
                );
                if part.final_fragment {
                    if part.sequence == u64::try_from(high_water).map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))? {
                        None
                    } else {
                        Some(TranscriptCursor::new(project, run, Some(part.sequence), cursor.high_water_sequence()))
                    }
                } else {
                    let offset = part.offset.checked_add(u64::try_from(part.json.len()).map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?).ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
                    cursor = cursor.with_fragment(hull_core::TranscriptFragmentCursor { sequence: part.sequence, message: part.message, offset, total_bytes: part.total_bytes });
                    Some(cursor)
                }
            } else if has_more {
                Some(TranscriptCursor::new(
                    project,
                    run,
                    last_sequence
                        .map(|sequence| {
                            u64::try_from(sequence).map_err(|source| {
                                StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source)
                            })
                        })
                        .transpose()?,
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source)
                    })?,
                ))
            } else {
                None
            };
            drop(statement);
            let page = TranscriptPage {
                project,
                run,
                high_water_sequence: Some(
                    u64::try_from(high_water).map_err(|source| {
                        StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source)
                    })?,
                ),
                blocks: records,
                fragment,
                next_cursor,
            };
            if serde_json::to_vec(&page)?.len() > max_bytes {
                return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
            }
            transaction.commit()?;
            Ok(page)
        })
    }
}
