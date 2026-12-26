use crate::valid_team_text;
use crate::{
    ContentHash, MissionId, ProjectId, SeatId, SeatModelRoute, SliceId, Store, StoreError,
    Timestamp, normalize_project_name, parse_id, timestamp_text,
};
use hull_core::PodId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamDefinition {
    pub project: ProjectId,
    pub name: String,
    pub project_lead_seat_id: Option<SeatId>,
    pub seats: Vec<ProjectTeamSeat>,
    pub pods: Vec<ProjectTeamPod>,
    pub missions: Vec<ProjectTeamMission>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamSeat {
    pub id: SeatId,
    pub name: String,
    pub role: String,
    pub icon: Option<String>,
    pub role_prompt: Option<String>,
    pub model: Option<SeatModelRoute>,
    pub pod: Option<PodId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamPod {
    pub id: PodId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamMission {
    pub id: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
    pub slices: Vec<ProjectTeamSlice>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamSlice {
    pub id: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamDefinitionSnapshot {
    pub root: PathBuf,
    pub definition: ProjectTeamDefinition,
    /// Hash of the `team.toml` Hull last wrote or read in sync with the store.
    pub synced_file_hash: Option<ContentHash>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectTeamDefinitionSyncOutcome {
    Created,
    Updated,
}

impl Store {
    /// Reads the authored project graph and model choices without runtime work state.
    ///
    /// # Errors
    /// Returns `ProjectNotFound` or a Store error when persisted definitions are malformed.
    pub fn project_team_definition(
        &self,
        project: ProjectId,
    ) -> Result<ProjectTeamDefinitionSnapshot, StoreError> {
        self.with_connection(|connection| load_definition(connection, project))
    }

    /// Records the hash of the team file Hull last wrote or found in sync, or clears it.
    ///
    /// # Errors
    /// Returns a Store error when persistence fails.
    pub fn set_project_team_file_hash(
        &self,
        project: ProjectId,
        hash: Option<&ContentHash>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "UPDATE projects SET team_file_hash=?2 WHERE id=?1",
                params![project.to_string(), hash.map(ContentHash::as_str)],
            )?;
            Ok(())
        })
    }

    /// Applies a folder-authored project graph in one transaction, preserving runtime state.
    ///
    /// File values replace definition fields for matching IDs and create missing rows. A missing
    /// lead ID leaves Runtime-owned lead lifecycle state unchanged. Omitted rows are retained
    /// because their runtime history may still reference them. Runs, messages, todos, active-work
    /// state, and last-active data are never written by this operation.
    ///
    /// # Errors
    /// Returns an error for an invalid graph, a project/root or ID conflict, or a database failure.
    pub fn sync_project_team_definition(
        &self,
        root: &Path,
        definition: &ProjectTeamDefinition,
    ) -> Result<ProjectTeamDefinitionSyncOutcome, StoreError> {
        let name = validate_definition(root, definition)?;
        let root = super::project_paths::canonical_project_root(root)?;
        let root_text = root
            .to_str()
            .ok_or(StoreError::Project(crate::ProjectErrorKind::InvalidRoot))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let created = ensure_project(&transaction, definition, &name, root_text)?;
            upsert_pods(&transaction, definition)?;
            upsert_seats(&transaction, definition)?;
            upsert_missions(&transaction, definition)?;
            if let Some(lead) = definition.project_lead_seat_id {
                transaction.execute(
                    "UPDATE projects SET lead_state='designated',lead_seat_id=?2 WHERE id=?1",
                    params![definition.project.to_string(), lead.to_string()],
                )?;
            }
            transaction.commit()?;
            Ok(if created {
                ProjectTeamDefinitionSyncOutcome::Created
            } else {
                ProjectTeamDefinitionSyncOutcome::Updated
            })
        })
    }
}

fn validate_definition(
    root: &Path,
    definition: &ProjectTeamDefinition,
) -> Result<String, StoreError> {
    if !root.is_absolute() || root.to_str().is_none() {
        return Err(StoreError::Project(crate::ProjectErrorKind::InvalidRoot));
    }
    const INVALID_DEFINITION: StoreError =
        StoreError::Project(crate::ProjectErrorKind::InvalidDefinition);
    let name = normalize_project_name(&definition.name)?;
    let mut seat_ids = HashSet::new();
    for seat in &definition.seats {
        if !seat_ids.insert(seat.id) || !valid_team_text(&seat.name) || !valid_team_text(&seat.role)
        {
            return Err(INVALID_DEFINITION);
        }
        super::project_work::roster::validate_seat_identity(&seat.icon, &seat.role_prompt)?;
        if let Some(route) = &seat.model {
            hull_core::SeatModelRoute::new(route.route_id.clone()).map_err(|_| {
                StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                    crate::SeatInputKind::ModelRoute,
                ))
            })?;
        }
    }
    let mut pod_ids = HashSet::new();
    let mut pod_names = HashSet::new();
    for pod in &definition.pods {
        if !pod_ids.insert(pod.id)
            || !pod_names.insert(pod.name.as_str())
            || !valid_team_text(&pod.name)
        {
            return Err(INVALID_DEFINITION);
        }
    }
    if definition
        .seats
        .iter()
        .any(|seat| seat.pod.is_some_and(|pod| !pod_ids.contains(&pod)))
        || definition
            .project_lead_seat_id
            .is_some_and(|lead| !seat_ids.contains(&lead))
    {
        return Err(INVALID_DEFINITION);
    }
    let mut mission_ids = HashSet::new();
    let mut slice_ids = HashSet::new();
    for mission in &definition.missions {
        if !mission_ids.insert(mission.id) || !valid_team_text(&mission.name) {
            return Err(INVALID_DEFINITION);
        }
        for slice in &mission.slices {
            if !slice_ids.insert(slice.id) || !valid_team_text(&slice.name) {
                return Err(INVALID_DEFINITION);
            }
        }
    }
    Ok(name)
}

fn ensure_project(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
    name: &str,
    root: &str,
) -> Result<bool, StoreError> {
    let project = definition.project.to_string();
    let existing: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,root FROM projects WHERE id=?1",
            [&project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((_, existing_root)) = existing {
        if existing_root != root {
            return Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict,
            ));
        }
        transaction.execute(
            "UPDATE projects SET name=?2 WHERE id=?1",
            params![project, name],
        )?;
        return Ok(false);
    }
    let root_project: Option<String> = transaction
        .query_row("SELECT id FROM projects WHERE root=?1", [root], |row| {
            row.get(0)
        })
        .optional()?;
    if root_project.is_some() {
        return Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict,
        ));
    }
    let created_at = Timestamp::now();
    let sort_order: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO projects(id,name,created_at,root,sort_order) VALUES(?1,?2,?3,?4,?5)",
        params![project, name, created_at.to_string(), root, sort_order],
    )?;
    Ok(true)
}

fn upsert_pods(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    if definition.pods.is_empty() {
        return Ok(());
    }
    let project = definition.project.to_string();
    let mut write_pod = transaction.prepare(
        "INSERT INTO pods(id,project_id,name,created_at)
         SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(SELECT 1 FROM pods WHERE id=?1 AND project_id<>?2)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name",
    )?;
    for pod in &definition.pods {
        let changed = write_pod.execute(params![
            pod.id.to_string(),
            project,
            pod.name,
            timestamp_text(Timestamp::now())
        ])?;
        if changed == 0 {
            return Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict,
            ));
        }
    }
    Ok(())
}

fn upsert_seats(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let project = definition.project.to_string();
    for seat in &definition.seats {
        // Existing seat identities belong to Hull, so imported identity fields remain ignored.
        let existing: Option<()> = transaction
            .query_row(
                "SELECT 1 FROM seats WHERE project_id=?1 AND id=?2",
                params![project, seat.id.to_string()],
                |_| Ok(()),
            )
            .optional()?;
        if existing.is_none() {
            super::project_work::roster::ensure_unique_seat_icon(
                transaction,
                definition.project,
                &seat.icon,
                seat.id,
            )?;
        }
        let current_json = seat.model.as_ref().map(serde_json::to_string).transpose()?;
        let changed = transaction.execute(
            "INSERT INTO seats(id,project_id,name,role,created_at,pod_id,model_route_current_json,icon,role_prompt)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,role=excluded.role,pod_id=excluded.pod_id
             WHERE seats.project_id=excluded.project_id",
            params![seat.id.to_string(), project, seat.name, seat.role, timestamp_text(Timestamp::now()), seat.pod.map(|id| id.to_string()), current_json, seat.icon, seat.role_prompt],
        )?;
        if changed == 0 {
            return Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict,
            ));
        }
        sync_seat_model(transaction, definition.project, seat)?;
    }
    Ok(())
}

fn sync_seat_model(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: &ProjectTeamSeat,
) -> Result<(), StoreError> {
    let Some(target) = seat.model.as_ref() else {
        return Ok(());
    };
    let current: Option<String> = transaction
        .query_row(
            "SELECT model_route_current_json FROM seats WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.id.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?;
    let current = current
        .map(|json| serde_json::from_str::<SeatModelRoute>(&json))
        .transpose()?;
    // The definition names only the route, so the seat's effort and speed stay while the route
    // does.
    if current.is_some_and(|current| current.route_id == target.route_id) {
        return Ok(());
    }
    super::seat_model::persist_route(transaction, Some(project), seat.id, target)
}

fn upsert_missions(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let project = definition.project.to_string();
    let mut write_mission = transaction.prepare(
        "INSERT INTO missions(id,project_id,name,goal,done_condition) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(id) DO UPDATE SET retired=0,name=excluded.name,goal=excluded.goal,done_condition=excluded.done_condition
         WHERE missions.project_id=excluded.project_id",
    )?;
    let mut write_slice = transaction.prepare(
        "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET retired=0,name=excluded.name WHERE slices.project_id=excluded.project_id AND slices.mission_id=excluded.mission_id",
    )?;
    for mission in &definition.missions {
        let mission_id = mission.id.to_string();
        let changed = write_mission.execute(params![
            mission_id,
            project,
            mission.name,
            mission.goal,
            mission.done_condition
        ])?;
        if changed == 0 {
            return Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict,
            ));
        }
        for slice in &mission.slices {
            let changed = write_slice.execute(params![
                slice.id.to_string(),
                project,
                mission_id,
                slice.name
            ])?;
            if changed == 0 {
                return Err(StoreError::Project(
                    crate::ProjectErrorKind::DefinitionConflict,
                ));
            }
        }
    }
    Ok(())
}

fn load_definition(
    connection: &Connection,
    project: ProjectId,
) -> Result<ProjectTeamDefinitionSnapshot, StoreError> {
    let project_row: Option<(String, String, Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT name,root,lead_seat_id,team_file_hash FROM projects WHERE id=?1",
            [project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((name, root, lead, file_hash)) = project_row else {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
    };
    let seats = load_seats(connection, project)?;
    let pods = load_pods(connection, project)?;
    let missions = load_active_missions(connection, project)?;
    Ok(ProjectTeamDefinitionSnapshot {
        root: PathBuf::from(root),
        definition: ProjectTeamDefinition {
            project,
            name,
            project_lead_seat_id: lead.map(|id| parse_id::<SeatId>(&id)).transpose()?,
            seats,
            pods,
            missions,
        },
        synced_file_hash: file_hash
            .map(ContentHash::new)
            .transpose()
            .map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?,
    })
}

fn load_seats(
    connection: &Connection,
    project: ProjectId,
) -> Result<Vec<ProjectTeamSeat>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,name,role,model_route_current_json,pod_id,icon,role_prompt
         FROM seats WHERE project_id=?1 ORDER BY rowid",
    )?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut seats = Vec::new();
    for row in rows {
        let (id, name, role, current, pod, icon, role_prompt) = row?;
        let model = current
            .map(|json| serde_json::from_str::<SeatModelRoute>(&json))
            .transpose()?;
        seats.push(ProjectTeamSeat {
            id: parse_id::<SeatId>(&id)?,
            name,
            role,
            icon,
            role_prompt,
            model,
            pod: pod.map(|id| parse_id::<PodId>(&id)).transpose()?,
        });
    }
    Ok(seats)
}

fn load_pods(
    connection: &Connection,
    project: ProjectId,
) -> Result<Vec<ProjectTeamPod>, StoreError> {
    let mut statement =
        connection.prepare("SELECT id,name FROM pods WHERE project_id=?1 ORDER BY rowid")?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, name) = row?;
        Ok(ProjectTeamPod {
            id: parse_id::<PodId>(&id)?,
            name,
        })
    })
    .collect()
}

pub(crate) fn load_active_missions(
    connection: &Connection,
    project: ProjectId,
) -> Result<Vec<ProjectTeamMission>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,name,goal,done_condition FROM missions WHERE project_id=?1 AND retired=0 ORDER BY rowid",
    )?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut slice_statement = connection.prepare(
        "SELECT id,name FROM slices WHERE project_id=?1 AND retired=0 AND mission_id=?2 ORDER BY rowid",
    )?;
    let mut missions = Vec::new();
    for row in rows {
        let (id, name, goal, done_condition) = row?;
        let id = parse_id::<MissionId>(&id)?;
        let slice_rows = slice_statement
            .query_map(params![project.to_string(), id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
        let slices = slice_rows
            .map(|row| {
                let (id, name) = row?;
                Ok(ProjectTeamSlice {
                    id: parse_id::<SliceId>(&id)?,
                    name,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        missions.push(ProjectTeamMission {
            id,
            name,
            goal,
            done_condition,
            slices,
        });
    }
    Ok(missions)
}

#[cfg(test)]
mod tests;
