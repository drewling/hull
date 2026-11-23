use crate::{
    MissionId, ProjectId, SeatId, SeatModelTarget, SliceId, Store, StoreError, Timestamp,
    normalize_project_name, parse_id, timestamp_text,
};
use hull_core::PodId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTeamDefinition {
    pub project: ProjectId,
    pub name: String,
    pub project_lead_seat_id: Option<SeatId>,
    pub seats: Vec<ProjectTeamSeat>,
    pub pods: Vec<ProjectTeamPod>,
    pub missions: Vec<ProjectTeamMission>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTeamSeat {
    pub id: SeatId,
    pub name: String,
    pub role: String,
    pub model: SeatModelTarget,
    pub pod: Option<PodId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTeamPod {
    pub id: PodId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTeamMission {
    pub id: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
    pub slices: Vec<ProjectTeamSlice>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTeamSlice {
    pub id: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectTeamDefinitionSnapshot {
    pub root: PathBuf,
    pub definition: ProjectTeamDefinition,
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

    /// Applies a folder-authored project graph in one transaction, preserving runtime state.
    ///
    /// File values replace definition fields for matching IDs and create missing rows. Omitted
    /// rows are retained because their runtime history may still reference them. Runs, messages,
    /// todos, active-work state, and last-active data are never written by this operation.
    ///
    /// # Errors
    /// Returns an error for an invalid graph, a project/root or ID conflict, or a database failure.
    pub fn sync_project_team_definition(
        &self,
        root: &Path,
        definition: ProjectTeamDefinition,
    ) -> Result<ProjectTeamDefinitionSyncOutcome, StoreError> {
        validate_definition(root, &definition)?;
        let root = super::project_paths::canonical_project_root(root)?;
        let root_text = root.to_str().ok_or(StoreError::InvalidProjectRoot)?;
        let name = normalize_project_name(&definition.name)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let created = ensure_project(&transaction, &definition, &name, root_text)?;
            upsert_pods(&transaction, &definition)?;
            upsert_seats(&transaction, &definition)?;
            upsert_missions(&transaction, &definition)?;
            sync_project_lead(&transaction, &definition)?;
            transaction.commit()?;
            Ok(if created {
                ProjectTeamDefinitionSyncOutcome::Created
            } else {
                ProjectTeamDefinitionSyncOutcome::Updated
            })
        })
    }
}

fn validate_definition(root: &Path, definition: &ProjectTeamDefinition) -> Result<(), StoreError> {
    if !root.is_absolute() || root.to_str().is_none() {
        return Err(StoreError::InvalidProjectRoot);
    }
    normalize_project_name(&definition.name)?;
    let mut seat_ids = HashSet::new();
    for seat in &definition.seats {
        if !seat_ids.insert(seat.id)
            || !valid_name(&seat.name)
            || seat.role.trim().is_empty()
            || seat.role.chars().count() > 128
            || seat.role.chars().any(char::is_control)
        {
            return Err(StoreError::InvalidProjectDefinition);
        }
        validate_model_target(&seat.model)?;
    }
    let mut pod_ids = HashSet::new();
    let mut pod_names = HashSet::new();
    for pod in &definition.pods {
        if !pod_ids.insert(pod.id) || !pod_names.insert(pod.name.as_str()) || !valid_name(&pod.name)
        {
            return Err(StoreError::InvalidProjectDefinition);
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
        return Err(StoreError::InvalidProjectDefinition);
    }
    let mut mission_ids = HashSet::new();
    let mut slice_ids = HashSet::new();
    for mission in &definition.missions {
        if !mission_ids.insert(mission.id) || !valid_name(&mission.name) {
            return Err(StoreError::InvalidProjectDefinition);
        }
        for slice in &mission.slices {
            if !slice_ids.insert(slice.id) || !valid_name(&slice.name) {
                return Err(StoreError::InvalidProjectDefinition);
            }
        }
    }
    Ok(())
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 128 && !value.chars().any(char::is_control)
}

fn validate_model_target(target: &SeatModelTarget) -> Result<(), StoreError> {
    if let SeatModelTarget::Explicit(route) = target {
        hull_core::SeatModelRoute::new(route.route_id.clone())
            .map_err(|_| StoreError::InvalidSeatModelRoute)?;
    }
    Ok(())
}

fn ensure_project(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
    name: &str,
    root: &str,
) -> Result<bool, StoreError> {
    let existing: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,root FROM projects WHERE id=?1",
            [definition.project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((_, existing_root)) = existing {
        if existing_root != root {
            return Err(StoreError::ProjectDefinitionConflict);
        }
        transaction.execute(
            "UPDATE projects SET name=?2 WHERE id=?1",
            params![definition.project.to_string(), name],
        )?;
        return Ok(false);
    }
    let root_project: Option<String> = transaction
        .query_row("SELECT id FROM projects WHERE root=?1", [root], |row| {
            row.get(0)
        })
        .optional()?;
    if root_project.is_some() {
        return Err(StoreError::ProjectDefinitionConflict);
    }
    let created_at = Timestamp::now();
    let sort_order: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO projects(id,name,created_at,root,sort_order) VALUES(?1,?2,?3,?4,?5)",
        params![
            definition.project.to_string(),
            name,
            created_at.to_string(),
            root,
            sort_order
        ],
    )?;
    Ok(true)
}

fn upsert_pods(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let project = definition.project.to_string();
    for pod in &definition.pods {
        ensure_entity_project(transaction, "pods", pod.id.to_string().as_str(), &project)?;
        transaction.execute(
            "INSERT INTO pods(id,project_id,name,created_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name WHERE pods.project_id=excluded.project_id",
            params![pod.id.to_string(), project, pod.name, timestamp_text(Timestamp::now())],
        )?;
    }
    Ok(())
}

fn upsert_seats(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let project = definition.project.to_string();
    for seat in &definition.seats {
        ensure_entity_project(transaction, "seats", seat.id.to_string().as_str(), &project)?;
        let current_json = serde_json::to_string(&seat.model)?;
        let changed = transaction.execute(
            "INSERT INTO seats(id,project_id,name,role,created_at,pod_id,model_route_current_json)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,role=excluded.role,pod_id=excluded.pod_id
             WHERE seats.project_id=excluded.project_id",
            params![seat.id.to_string(), project, seat.name, seat.role, timestamp_text(Timestamp::now()), seat.pod.map(|id| id.to_string()), current_json],
        )?;
        if changed == 0 {
            return Err(StoreError::ProjectDefinitionConflict);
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
    let row: Option<(Option<String>, Option<String>, i64)> = transaction
        .query_row(
            "SELECT model_route_current_json,model_route_pending_json,model_route_revision
             FROM seats WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((current_json, pending_json, revision)) = row else {
        return Err(StoreError::SeatNotFound);
    };
    let current = current_json
        .map(|json| serde_json::from_str::<SeatModelTarget>(&json))
        .transpose()?
        .unwrap_or(SeatModelTarget::HostDefault);
    let pending = pending_json
        .map(|json| serde_json::from_str::<SeatModelTarget>(&json))
        .transpose()?;
    if pending.as_ref().unwrap_or(&current) == &seat.model {
        return Ok(());
    }
    let next_revision = revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
    let model_json = serde_json::to_string(&seat.model)?;
    if seat_has_active_work(transaction, project, seat.id)? {
        transaction.execute(
            "UPDATE seats SET model_route_pending_json=?3,model_route_revision=?4,model_route_outcome='pending'
             WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.id.to_string(), model_json, next_revision],
        )?;
    } else {
        transaction.execute(
            "UPDATE seats SET model_route_current_json=?3,model_route_pending_json=NULL,
             model_route_revision=?4,model_route_outcome='applied' WHERE project_id=?1 AND id=?2",
            params![
                project.to_string(),
                seat.id.to_string(),
                model_json,
                next_revision
            ],
        )?;
    }
    Ok(())
}

fn seat_has_active_work(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND seat_id=?2 AND state='running')",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn upsert_missions(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let project = definition.project.to_string();
    for mission in &definition.missions {
        ensure_entity_project(
            transaction,
            "missions",
            mission.id.to_string().as_str(),
            &project,
        )?;
        transaction.execute(
            "INSERT INTO missions(id,project_id,name,goal,done_condition) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,goal=excluded.goal,done_condition=excluded.done_condition
             WHERE missions.project_id=excluded.project_id",
            params![mission.id.to_string(), project, mission.name, mission.goal, mission.done_condition],
        )?;
        for slice in &mission.slices {
            ensure_entity_project(
                transaction,
                "slices",
                slice.id.to_string().as_str(),
                &project,
            )?;
            let existing_parent: Option<String> = transaction
                .query_row(
                    "SELECT mission_id FROM slices WHERE project_id=?1 AND id=?2",
                    params![project, slice.id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if existing_parent
                .as_deref()
                .is_some_and(|parent| parent != mission.id.to_string())
            {
                return Err(StoreError::ProjectDefinitionConflict);
            }
            transaction.execute(
                "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name WHERE slices.project_id=excluded.project_id AND slices.mission_id=excluded.mission_id",
                params![slice.id.to_string(), project, mission.id.to_string(), slice.name],
            )?;
        }
    }
    Ok(())
}

fn sync_project_lead(
    transaction: &Transaction<'_>,
    definition: &ProjectTeamDefinition,
) -> Result<(), StoreError> {
    let Some(lead) = definition.project_lead_seat_id else {
        transaction.execute(
            "UPDATE projects SET lead_state='uninitialized',lead_seat_id=NULL
             WHERE id=?1 AND lead_state='designated'",
            [definition.project.to_string()],
        )?;
        return Ok(());
    };
    let lead_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE project_id=?1 AND id=?2)",
        params![definition.project.to_string(), lead.to_string()],
        |row| row.get(0),
    )?;
    if !lead_exists {
        return Err(StoreError::InvalidProjectDefinition);
    }
    transaction.execute(
        "UPDATE projects SET lead_state='designated',lead_seat_id=?2 WHERE id=?1 AND lead_state!='revoked'",
        params![definition.project.to_string(), lead.to_string()],
    )?;
    Ok(())
}

fn ensure_entity_project(
    transaction: &Transaction<'_>,
    table: &str,
    id: &str,
    project: &str,
) -> Result<(), StoreError> {
    let query = format!("SELECT project_id FROM {table} WHERE id=?1");
    let existing: Option<String> = transaction
        .query_row(&query, [id], |row| row.get(0))
        .optional()?;
    if existing.as_deref().is_some_and(|owner| owner != project) {
        return Err(StoreError::ProjectDefinitionConflict);
    }
    Ok(())
}

fn load_definition(
    connection: &Connection,
    project: ProjectId,
) -> Result<ProjectTeamDefinitionSnapshot, StoreError> {
    let project_row: Option<(String, String, String, Option<String>)> = connection
        .query_row(
            "SELECT name,root,created_at,lead_seat_id FROM projects WHERE id=?1",
            [project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((name, root, _created, lead)) = project_row else {
        return Err(StoreError::ProjectNotFound);
    };
    let seats = load_seats(connection, project)?;
    let pods = load_pods(connection, project)?;
    let missions = load_missions(connection, project)?;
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
    })
}

fn load_seats(
    connection: &Connection,
    project: ProjectId,
) -> Result<Vec<ProjectTeamSeat>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,name,role,model_route_current_json,model_route_pending_json,pod_id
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
        ))
    })?;
    let mut seats = Vec::new();
    for row in rows {
        let (id, name, role, current, pending, pod) = row?;
        let current = current
            .map(|json| serde_json::from_str::<SeatModelTarget>(&json))
            .transpose()?
            .unwrap_or(SeatModelTarget::HostDefault);
        let model = pending
            .map(|json| serde_json::from_str::<SeatModelTarget>(&json))
            .transpose()?
            .unwrap_or(current);
        seats.push(ProjectTeamSeat {
            id: parse_id::<SeatId>(&id)?,
            name,
            role,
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

fn load_missions(
    connection: &Connection,
    project: ProjectId,
) -> Result<Vec<ProjectTeamMission>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,name,goal,done_condition FROM missions WHERE project_id=?1 ORDER BY rowid",
    )?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut missions = Vec::new();
    for row in rows {
        let (id, name, goal, done_condition) = row?;
        let id = parse_id::<MissionId>(&id)?;
        let mut slice_statement = connection.prepare(
            "SELECT id,name FROM slices WHERE project_id=?1 AND mission_id=?2 ORDER BY rowid",
        )?;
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
