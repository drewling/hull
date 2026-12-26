use super::{
    MAX_PROJECT_ROSTER_LIMIT, OptionalExtension, PodRecord, ProjectId, ProjectRecord,
    ProjectRoster, ProjectSeatCursor, ProjectSeatPage, SeatId, SeatRecord, Store, StoreError,
    Timestamp, TransactionBehavior, params, parse_id, parse_timestamp, validate_project_exists,
};
use hull_core::{Actor, CreateSeatInput, PodId, RunId};
use std::path::PathBuf;

/// Rejects a name another project seat already uses, ignoring case and surrounding space, so
/// teammates can address every seat by name.
pub(crate) fn ensure_unique_seat_name(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    name: &str,
    seat: SeatId,
) -> Result<(), StoreError> {
    let wanted = name.trim().to_lowercase();
    let mut statement = transaction.prepare("SELECT id,name FROM seats WHERE project_id=?1")?;
    let mut rows = statement.query([project.to_string()])?;
    while let Some(row) = rows.next()? {
        let existing: SeatId = parse_id(&row.get::<_, String>(0)?)?;
        if existing != seat && row.get::<_, String>(1)?.trim().to_lowercase() == wanted {
            return Err(StoreError::Team(crate::TeamErrorKind::SeatNameTaken(
                existing,
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_seat_identity(
    icon: &Option<String>,
    role_prompt: &Option<String>,
) -> Result<(), StoreError> {
    if icon
        .as_ref()
        .is_some_and(|icon| !hull_core::SEAT_ICON_NAMES.contains(&icon.as_str()))
        || role_prompt.as_ref().is_some_and(|prompt| {
            prompt.trim().is_empty() || prompt.len() > hull_core::MAX_SEAT_ROLE_PROMPT_BYTES
        })
    {
        return Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Identity,
        )));
    }
    Ok(())
}

pub(crate) fn ensure_unique_seat_icon(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    icon: Option<&str>,
    seat: SeatId,
) -> Result<(), StoreError> {
    let Some(icon) = icon else {
        return Ok(());
    };
    // Team imports preserve existing icons, including duplicates from earlier versions.
    let taken: Option<String> = transaction
        .query_row(
            "SELECT id FROM seats WHERE project_id=?1 AND icon=?2
               AND NOT EXISTS (SELECT 1 FROM seats WHERE id=?3)",
            params![project.to_string(), icon, seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(taken) = taken {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatIconTaken(
            parse_id(&taken)?,
        )));
    }
    Ok(())
}

fn insert_seat(
    transaction: &rusqlite::Transaction<'_>,
    input: CreateSeatInput,
    pod: Option<PodId>,
) -> Result<(), StoreError> {
    let CreateSeatInput {
        project,
        seat,
        name,
        role,
        icon,
        role_prompt,
        initial_model,
        checkout,
        first_brief,
        ..
    } = input;
    let initial_model = crate::seat_model::route_json(initial_model.as_ref())?;
    if !crate::valid_team_text(&role) {
        return Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Role,
        )));
    }
    validate_seat_identity(&icon, &role_prompt)?;
    if first_brief.as_ref().is_some_and(|brief| {
        brief.trim().is_empty() || brief.len() > hull_core::MAX_SEAT_ROLE_PROMPT_BYTES
    }) {
        return Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::FirstBrief,
        )));
    }
    validate_project_exists(transaction, project)?;
    if let Some(pod) = pod {
        let valid: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pods WHERE id=?1 AND project_id=?2)",
            params![pod.to_string(), project.to_string()],
            |row| row.get(0),
        )?;
        if !valid {
            return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                crate::PodErrorKind::NotFound,
            )));
        }
    }
    let seat_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
        [seat.to_string()],
        |row| row.get(0),
    )?;
    if seat_exists {
        return Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "seat already exists",
        )));
    }
    // The sidebar tells seats apart by their symbol.
    ensure_unique_seat_icon(transaction, project, icon.as_deref(), seat)?;
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at,model_route_current_json,icon,role_prompt,pod_id,checkout_path,first_brief) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![seat.to_string(), project.to_string(), name, role, Timestamp::now().to_string(), initial_model, icon, role_prompt, pod.map(|id| id.to_string()), checkout.as_deref().map(|path| std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str())), first_brief],
    )?;
    Ok(())
}

impl Store {
    /// Returns the persistent role instructions for a seat.
    ///
    /// # Errors
    /// Returns an error if the seat is absent from the requested scope or the read fails.
    pub fn seat_role_prompt(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<String>, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    "SELECT role_prompt FROM seats WHERE project_id IS ?1 AND id=?2",
                    params![project.map(|id| id.to_string()), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
        })
    }

    /// Lists project seats that need persistent role instructions.
    ///
    /// # Errors
    /// Returns an error if the project is absent or the read fails.
    pub fn project_seats_without_role_prompt(
        &self,
        project: ProjectId,
    ) -> Result<Vec<(SeatId, String)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT id,name,role_prompt FROM seats WHERE project_id=?1 ORDER BY created_at,id",
            )?;
            let seats = statement
                .query_map([project.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .map(|seat| {
                    let (id, name, role_prompt) = seat?;
                    Ok((parse_id(&id)?, name, role_prompt))
                })
                .filter_map(|seat| match seat {
                    Ok((id, name, role_prompt))
                        if role_prompt
                            .as_deref()
                            .is_none_or(|prompt| prompt.trim().is_empty()) =>
                    {
                        Some(Ok((id, name)))
                    }
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            drop(statement);
            transaction.commit()?;
            Ok(seats)
        })
    }

    /// Replaces a seat's persistent role prompt; `None` clears it so the seat inherits only
    /// Hull and project instructions. An agent's edit names the run it was made in.
    ///
    /// # Errors
    /// Returns an error if the prompt is blank or too long, the seat is absent from the
    /// project, the run is no longer live, or persistence fails.
    pub fn set_seat_role_prompt(
        &self,
        project: ProjectId,
        seat: SeatId,
        role_prompt: Option<String>,
        run_owner: Option<(hull_core::RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        validate_seat_identity(&None, &role_prompt)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some((_, owner)) = run_owner {
                crate::team_composition::validate_seat_mutation(
                    &transaction,
                    project,
                    Actor::Seat(owner),
                    run_owner,
                )?;
            }
            let changed = transaction.execute(
                "UPDATE seats SET role_prompt=?3 WHERE project_id=?1 AND id=?2",
                params![project.to_string(), seat.to_string(), role_prompt],
            )?;
            if changed == 0 {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            transaction.commit()?;
            Ok(())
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
        project: ProjectId,
        seat: SeatId,
        name: &str,
        role: &str,
    ) -> Result<(), StoreError> {
        self.create_seat_configured(CreateSeatInput {
            project,
            seat,
            name: name.to_owned(),
            role: role.to_owned(),
            icon: None,
            role_prompt: None,
            actor: Actor::User,
            initial_model: None,
            checkout: None,
            first_brief: None,
        })
    }

    /// Creates a project member with the model chosen at creation.
    ///
    /// # Errors
    /// Returns an error when seat creation or the initial route is invalid.
    pub fn create_seat_configured(&self, input: CreateSeatInput) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            insert_seat(&transaction, input, None)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a project member under a live run owner's authority. A brief in `input` waits for
    /// the seat's first assigned task; creating the seat starts no work.
    ///
    /// # Errors
    /// Returns an error if the actor, run, pod or seat is invalid, or persistence fails.
    pub fn create_seat_for_run(
        &self,
        input: CreateSeatInput,
        pod: Option<PodId>,
        authority: (RunId, SeatId),
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::team_composition::validate_seat_mutation(
                &transaction,
                input.project,
                input.actor,
                Some(authority),
            )?;
            ensure_unique_seat_name(&transaction, input.project, &input.name, input.seat)?;
            insert_seat(&transaction, input, pod)?;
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
    /// Returns [`crate::ProjectErrorKind::NotFound`] when the project is absent or
    /// [`crate::ReadErrorKind::LimitExceeded`] when `limit` is zero or exceeds 500.
    pub fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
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
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            };
            let project_record = ProjectRecord {
                id: project,
                name,
                root: PathBuf::from(root),
                created_at: parse_timestamp(&created_at)?,
                added_folders: crate::project_folders::load_folders(&transaction, project)?
                    .added()
                    .to_vec(),
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats WHERE project_id=?1 ORDER BY created_at,id LIMIT ?2",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?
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
        self.project_seat_page_inner(project, after, limit, None)
    }

    /// Reads an active target project's seat page for any live run owner.
    ///
    /// Run ownership, target-project validation, and the page share one SQLite snapshot.
    ///
    /// # Errors
    /// Returns an error for an invalid run owner, missing/archived target, or invalid paging.
    pub fn active_project_seat_page_for_run_owner(
        &self,
        caller: (RunId, SeatId),
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        self.project_seat_page_inner(project, after, limit, Some(caller))
    }

    fn project_seat_page_inner(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
        caller: Option<(RunId, SeatId)>,
    ) -> Result<ProjectSeatPage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        if after.is_some_and(|cursor| cursor.project != project) {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            if let Some((run, owner)) = caller {
                crate::runs::validate_live_run_owner(&transaction, run, owner)?;
                let active: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                    [project.to_string()],
                    |row| row.get(0),
                )?;
                if !active {
                    return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
                }
            } else {
                validate_project_exists(&transaction, project)?;
            }
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id,model_route_current_json,role_prompt,
                     (SELECT MAX(COALESCE(ended_at,started_at)) FROM runs WHERE seat_id=seats.id)
                 FROM seats
                 WHERE project_id=?1
                 AND (?2 IS NULL OR created_at>?2 OR (created_at=?2 AND id>?3))
                 ORDER BY created_at,id LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    after.map(|cursor| cursor.created_at.as_str()),
                    after.map(|cursor| cursor.seat.to_string()),
                    i64::try_from(limit + 1).map_err(|source| StoreError::caused(
                        StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                        source
                    ))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                },
            )?;
            let mut seats = Vec::new();
            let mut last_key = None;
            let mut has_more = false;
            for row in rows {
                let (id, name, role, created_at, pod, route, role_prompt, last_worked) = row?;
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                let seat = parse_id(&id)?;
                let created_at_timestamp = parse_timestamp(&created_at)?;
                last_key = Some((created_at, seat));
                seats.push((
                    SeatRecord {
                        id: seat,
                        project,
                        name,
                        role,
                        created_at: created_at_timestamp,
                        pod: pod.as_deref().map(parse_id).transpose()?,
                    },
                    route
                        .map(|route| serde_json::from_str(&route))
                        .transpose()?,
                    role_prompt.is_some_and(|prompt| !prompt.trim().is_empty()),
                    last_worked,
                ));
            }
            drop(statement);
            let next_cursor =
                last_key
                    .filter(|_| has_more)
                    .map(|(created_at, seat)| ProjectSeatCursor {
                        project,
                        created_at,
                        seat,
                    });
            transaction.commit()?;
            Ok(ProjectSeatPage { seats, next_cursor })
        })
    }
}
