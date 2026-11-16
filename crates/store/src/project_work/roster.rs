use super::{
    CommandId, MAX_PROJECT_ROSTER_LIMIT, OptionalExtension, PodRecord, ProjectId, ProjectRecord,
    ProjectRoster, ProjectSeatCursor, ProjectSeatPage, SeatId, SeatRecord, Store, StoreError,
    Timestamp, TransactionBehavior, params, parse_id, parse_timestamp, validate_project_exists,
};
use hull_core::{Actor, CreateSeatInput, RunId};
use std::path::PathBuf;

impl Store {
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
    ) -> Result<(), StoreError> {
        self.create_seat_inner(
            CreateSeatInput {
                command_id,
                project,
                seat,
                name: name.to_owned(),
                role: role.to_owned(),
                actor: Actor::User,
                initial_model: None,
            },
            None,
        )
    }

    /// Creates a project member with the model chosen at creation.
    ///
    /// # Errors
    /// Returns an error when seat creation or the initial route is invalid.
    pub fn create_seat_configured(&self, input: CreateSeatInput) -> Result<(), StoreError> {
        self.create_seat_inner(input, None)
    }

    /// Creates a project member under a live run owner's authority.
    ///
    /// # Errors
    /// Returns an error if the actor or run is invalid, or seat creation fails.
    pub fn create_seat_for_run(
        &self,
        input: CreateSeatInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<(), StoreError> {
        self.create_seat_inner(input, Some((run, owner)))
    }

    fn create_seat_inner(
        &self,
        input: CreateSeatInput,
        authority: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::team_composition::validate_seat_mutation(
                &transaction,
                input.project,
                input.actor,
                authority,
            )?;
            let CreateSeatInput {
                project,
                seat,
                name,
                role,
                initial_model,
                ..
            } = input;
            let initial_model = initial_model.map(|route| {
                hull_core::SeatModelRoute::new(route.route_id)
                    .map(hull_core::SeatModelTarget::Explicit)
                    .map_err(|_| StoreError::InvalidSeatModelRoute)
                    .and_then(|target| serde_json::to_string(&target).map_err(StoreError::from))
            }).transpose()?;
            if role.trim().is_empty()
                || role.chars().count() > 128
                || role.chars().any(char::is_control)
            {
                return Err(StoreError::InvalidSeatRole);
            }
            validate_project_exists(&transaction, project)?;
            let seat_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if seat_exists {
                return Err(StoreError::SeatAlreadyExists);
            }
            transaction.execute(
                "INSERT INTO seats(id,project_id,name,role,created_at,model_route_current_json) VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    seat.to_string(),
                    project.to_string(),
                    name,
                    role,
                    created_at.to_string(),
                    initial_model
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reads a coherent, bounded project roster.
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
            let project_row: Option<(String, String, String)> = transaction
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
                root: PathBuf::from(root),
                created_at: parse_timestamp(&created_at)?,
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
            transaction.commit()?;
            Ok(ProjectRoster {
                project: project_record,
                pods,
                seats,
                has_more,
            })
        })
    }

    /// Reads a bounded page ordered by creation time and stable ID.
    ///
    /// # Errors
    /// Returns `ProjectNotFound`, `LimitExceeded`, or a cursor error when the cursor is invalid.
    pub fn project_seat_page(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        self.project_seat_page_inner(project, after, limit, false, None)
    }

    /// Reads a page only when the project is active, in the same snapshot as the roster.
    ///
    /// # Errors
    /// Returns `ProjectNotFound` for missing or archived projects, or a paging error.
    pub fn active_project_seat_page(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        self.project_seat_page_inner(project, after, limit, true, None)
    }

    /// Reads an active target project's seat page for any live run owner.
    ///
    /// Run ownership, target-project validation, and the page share one SQLite snapshot.
    ///
    /// # Errors
    /// Returns an error for an invalid run owner, missing/archived target, or invalid paging.
    pub fn active_project_seat_page_for_run_owner(
        &self,
        run: RunId,
        owner: SeatId,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        self.project_seat_page_inner(project, after, limit, true, Some((run, owner)))
    }

    fn project_seat_page_inner(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
        active_only: bool,
        authority: Option<(RunId, SeatId)>,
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
            if let Some((run, owner)) = authority {
                crate::runs::validate_live_run_owner(&transaction, run, owner)?;
            }
            if active_only {
                let active: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                    [project.to_string()],
                    |row| row.get(0),
                )?;
                if !active {
                    return Err(StoreError::ProjectNotFound);
                }
            } else {
                validate_project_exists(&transaction, project)?;
            }
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats
                 WHERE project_id=?1
                 AND (?2 IS NULL OR created_at>?2 OR (created_at=?2 AND id>?3))
                 ORDER BY created_at,id LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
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
