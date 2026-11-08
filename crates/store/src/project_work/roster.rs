use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, EventCursor,
    MAX_PROJECT_ROSTER_LIMIT, OptionalExtension, PodRecord, ProjectId, ProjectRecord,
    ProjectRoster, ProjectSeatCursor, ProjectSeatPage, Scope, SeatId, SeatRecord, SourceRevision,
    Store, StoreError, Timestamp, TransactionBehavior, append_event, lifecycle, params, parse_id,
    parse_timestamp, validate_project_exists,
};
use std::path::PathBuf;

impl Store {
    /// Creates a seat and pins its authored instructions as a portable project source.
    ///
    /// # Errors
    /// Returns an error if the run is not owned by the designated lead, the seat or role is
    /// invalid, the project is missing, or the transaction cannot be committed.
    #[allow(clippy::too_many_arguments)]
    pub fn create_seat_with_portable_instructions(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: &str,
        role: &str,
        source: &SourceRevision,
        run: hull_core::RunId,
        lead: SeatId,
        tool_round: u64,
    ) -> Result<CommitReceipt, StoreError> {
        let round = i64::try_from(tool_round)
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectMutation, source))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::team_composition::validate_lead_mutation(
                &transaction,
                project,
                Actor::Seat(lead),
                Some((run, lead)),
            )?;
            let receipt = create_seat_in_transaction(
                &transaction,
                command_id,
                project,
                seat,
                name,
                role,
                Actor::Seat(lead),
                Some(source),
            )?;
            transaction.execute(
                "UPDATE project_mutation_rounds SET state='unavailable'
                  WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4",
                params![project.to_string(), lead.to_string(), run.to_string(), round],
            )?;
            transaction.execute(
                "DELETE FROM project_mutation_snapshots
                  WHERE round_id=(SELECT id FROM project_mutation_rounds
                                   WHERE project_id=?1 AND seat_id=?2 AND run_id=?3 AND tool_round=?4)",
                params![project.to_string(), lead.to_string(), run.to_string(), round],
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a durable project member with a descriptive role.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the seat ID is already registered, the
    /// role is invalid, or persistence fails.
    pub fn create_seat(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: &str,
        role: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let receipt = create_seat_in_transaction(
                &transaction,
                command_id,
                project,
                seat,
                name,
                role,
                Actor::User,
                None,
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads a coherent, bounded project roster and its latest project event cursor.
    ///
    /// The project timestamp is absent only for rows migrated from a schema that did not record it.
    /// Seats are ordered by creation time and then stable ID. `has_more` reports truncation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the project is absent or
    /// [`StoreError::LimitExceeded`] when `limit` is zero or exceeds 500.
    pub fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project_row: Option<(String, Option<String>, Option<String>)> = transaction
                .query_row(
                    "SELECT name,created_at,root FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((name, created_at, root)) = project_row else {
                return Err(StoreError::ProjectNotFound);
            };
            let project_record = ProjectRecord {
                id: project,
                name,
                root: root.map(PathBuf::from),
                created_at: created_at
                    .as_deref()
                    .map(parse_timestamp)
                    .transpose()?,
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats WHERE project_id=?1 ORDER BY created_at,id LIMIT ?2",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
            ])?;
            let mut seats = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                seats.push(SeatRecord {
                    id: parse_id(&row.get::<_, String>(0)?)?,
                    project,
                    name: row.get(1)?,
                    role: row.get(2)?,
                    created_at: parse_timestamp(&row.get::<_, String>(3)?)?,
                    pod: row
                        .get::<_, Option<String>>(4)?
                        .as_deref()
                        .map(parse_id)
                        .transpose()?,
                });
            }
            drop(rows);
            drop(statement);
            let mut statement = transaction.prepare(
                "SELECT id,name,created_at FROM pods WHERE project_id=?1 ORDER BY created_at,id",
            )?;
            let pod_rows = statement.query_map([project.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut pods = Vec::new();
            for row in pod_rows {
                let (id, name, created_at) = row?;
                pods.push(PodRecord {
                    id: parse_id(&id)?,
                    project,
                    name,
                    created_at: parse_timestamp(&created_at)?,
                });
            }
            drop(statement);
            let cursor = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get::<_, i64>(0),
            )?;
            transaction.commit()?;
            Ok(ProjectRoster {
                project: project_record,
                pods,
                seats,
                cursor: EventCursor::new(
                    u64::try_from(cursor).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ),
                has_more,
            })
        })
    }

    /// Reads a bounded page ordered by creation time and stable ID.
    /// The first page's project event high-water freezes membership, excluding seats created during
    /// continuation even if their timestamps sort before or within the existing roster.
    ///
    /// # Errors
    /// Returns `ProjectNotFound`, `LimitExceeded`, or a cursor error when the cursor is invalid.
    pub fn project_seat_page(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        if after.is_some_and(|cursor| cursor.project != project) {
            return Err(StoreError::InvalidProjectRosterCursor);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let current_high_water: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let high_water = match after {
                Some(cursor)
                    if cursor.high_water > 0 && cursor.high_water <= current_high_water =>
                {
                    cursor.high_water
                }
                Some(_) => return Err(StoreError::InvalidProjectRosterCursor),
                None => current_high_water,
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats
                 WHERE project_id=?1
                 AND id IN (
                     SELECT json_extract(payload,'$.event.data.seat') FROM events
                     WHERE project_id=?1 AND cursor<=?2
                     AND json_extract(payload,'$.event.kind')='seat_created'
                 )
                 AND (?3 IS NULL OR created_at>?3 OR (created_at=?3 AND id>?4))
                 ORDER BY created_at,id LIMIT ?5",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    high_water,
                    after.map(|cursor| cursor.created_at.as_str()),
                    after.map(|cursor| cursor.seat.to_string()),
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )?;
            let mut seats = Vec::new();
            let mut last_key = None;
            let mut has_more = false;
            for row in rows {
                let (id, name, role, created_at, pod) = row?;
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                let seat = parse_id(&id)?;
                let created_at_timestamp = parse_timestamp(&created_at)?;
                last_key = Some((created_at, seat));
                seats.push(SeatRecord {
                    id: seat,
                    project,
                    name,
                    role,
                    created_at: created_at_timestamp,
                    pod: pod.as_deref().map(parse_id).transpose()?,
                });
            }
            drop(statement);
            let next_cursor = has_more
                .then(|| {
                    last_key.map(|(created_at, seat)| ProjectSeatCursor {
                        project,
                        high_water,
                        created_at,
                        seat,
                    })
                })
                .flatten();
            transaction.commit()?;
            Ok(ProjectSeatPage { seats, next_cursor })
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn create_seat_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    name: &str,
    role: &str,
    actor: Actor,
    source: Option<&SourceRevision>,
) -> Result<CommitReceipt, StoreError> {
    if role.trim().is_empty() || role.chars().count() > 128 || role.chars().any(char::is_control) {
        return Err(StoreError::InvalidSeatRole);
    }
    let project_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if !project_exists {
        return Err(StoreError::ProjectNotFound);
    }
    let seat_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
        [seat.to_string()],
        |row| row.get(0),
    )?;
    if seat_exists {
        return Err(StoreError::SeatAlreadyExists);
    }
    let created_at = Timestamp::now();
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES (?1,?2,?3,?4,?5)",
        params![
            seat.to_string(),
            project.to_string(),
            name,
            role,
            created_at
                .as_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
        ],
    )?;
    lifecycle::initialize_seat_lifecycle(transaction, project, seat, created_at)?;
    transaction.execute(
        "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'automatic',0)",
        params![project.to_string(), seat.to_string()],
    )?;
    if let Some(source) = source {
        transaction.execute(
            "INSERT INTO portable_definition_sources(project_id,entity_kind,entity_id,path,content_hash) VALUES(?1,'seat',?2,?3,?4)",
            params![project.to_string(), seat.to_string(), source.path.as_str(), source.content_hash.as_str()],
        )?;
    }
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let cursor = append_event(
        transaction,
        &scope,
        AggregateId::Seat(seat),
        1,
        command_id,
        actor,
        DomainEvent::SeatCreated {
            seat,
            name: name.to_owned(),
            role: role.to_owned(),
        },
    )?;
    Ok(CommitReceipt {
        command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: None,
        queue_item: None,
    })
}
