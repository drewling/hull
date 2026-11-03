use crate::{Store, StoreError};
use hull_core::{Actor, DecisionSnapshot, EventCursor, MissionId, ProjectId, SliceId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One mission and its slices for the project sidebar.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectMission {
    pub id: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
    /// Open decisions routed to the user in this mission or any of its slices.
    pub needs_you_count: u64,
    pub slices: Vec<ProjectSlice>,
}

/// One slice in a project sidebar mission row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSlice {
    pub id: SliceId,
    pub name: String,
    /// Open decisions routed to the user in this exact slice scope.
    pub needs_you_count: u64,
}

/// Coherent, restart-safe mission tree and its project event cursor.
/// Mission order and slice order follow durable insertion order; mission counts include slices.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectMissionSnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub missions: Vec<ProjectMission>,
}

impl Store {
    /// Reads the project's mission tree and current user-routed open-decision counts atomically.
    ///
    /// Mission and slice order follows their durable insertion order. Counts are derived from the
    /// latest decision snapshot at the returned project cursor, so answered or rerouted decisions
    /// do not remain visible after a restart.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the project does not exist, or a Store error
    /// when persisted data cannot be read or decoded.
    pub fn project_mission_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectMissionSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project_exists: Option<i64> = transaction
                .query_row(
                    "SELECT 1 FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if project_exists.is_none() {
                return Err(StoreError::ProjectNotFound);
            }

            let cursor = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get::<_, i64>(0),
            )?;
            let cursor = EventCursor::new(
                u64::try_from(cursor)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            let mut missions = load_missions(&transaction, project)?;
            let counts = load_needs_you_counts(&transaction, project, cursor)?;
            for mission in &mut missions {
                let mut mission_count =
                    counts.mission_direct.get(&mission.id).copied().unwrap_or(0);
                for slice in &mut mission.slices {
                    slice.needs_you_count = counts.slice.get(&slice.id).copied().unwrap_or(0);
                    mission_count = mission_count
                        .checked_add(slice.needs_you_count)
                        .ok_or(StoreError::MalformedRecord)?;
                }
                mission.needs_you_count = mission_count;
            }
            transaction.commit()?;
            Ok(ProjectMissionSnapshot {
                project,
                cursor,
                missions,
            })
        })
    }
}

fn load_missions(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
) -> Result<Vec<ProjectMission>, StoreError> {
    let mut statement = transaction.prepare(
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
        missions.push(ProjectMission {
            id: crate::parse_id(&id)?,
            name,
            goal,
            done_condition,
            needs_you_count: 0,
            slices: Vec::new(),
        });
    }
    drop(statement);

    let mut slices_statement = transaction
        .prepare("SELECT id,mission_id,name FROM slices WHERE project_id=?1 ORDER BY rowid")?;
    let slices = slices_statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let by_id: HashMap<MissionId, usize> = missions
        .iter()
        .enumerate()
        .map(|(index, mission)| (mission.id, index))
        .collect();
    for row in slices {
        let (slice, mission, name) = row?;
        let mission_id: MissionId = crate::parse_id(&mission)?;
        let Some(index) = by_id.get(&mission_id).copied() else {
            return Err(StoreError::MalformedRecord);
        };
        missions[index].slices.push(ProjectSlice {
            id: crate::parse_id(&slice)?,
            name,
            needs_you_count: 0,
        });
    }
    Ok(missions)
}

#[derive(Default)]
struct NeedsYouCounts {
    mission_direct: HashMap<MissionId, u64>,
    slice: HashMap<SliceId, u64>,
}

fn load_needs_you_counts(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    cursor: EventCursor,
) -> Result<NeedsYouCounts, StoreError> {
    let holder = serde_json::to_string(&Actor::User)?;
    let mut statement = transaction.prepare(
        "SELECT d.snapshot_json FROM decision_snapshots d
         WHERE d.project_id=?1 AND d.cursor=(
             SELECT MAX(d2.cursor) FROM decision_snapshots d2
             WHERE d2.project_id=d.project_id AND d2.decision_id=d.decision_id AND d2.cursor<=?2
         ) AND d.state='open' AND d.current_holder_json=?3
         ORDER BY d.cursor,d.decision_id",
    )?;
    let rows = statement.query_map(
        params![
            project.to_string(),
            i64::try_from(cursor.get())
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            holder,
        ],
        |row| row.get::<_, String>(0),
    )?;
    let mut counts = NeedsYouCounts::default();
    for row in rows {
        let snapshot: DecisionSnapshot = serde_json::from_str(&row?)?;
        let scope = snapshot.request.scope;
        if scope.project() != project {
            return Err(StoreError::MalformedRecord);
        }
        let Some(mission) = scope.mission() else {
            continue;
        };
        if let Some(slice) = scope.slice() {
            let value = counts.slice.entry(slice).or_default();
            *value = value.checked_add(1).ok_or(StoreError::MalformedRecord)?;
        } else {
            let value = counts.mission_direct.entry(mission).or_default();
            *value = value.checked_add(1).ok_or(StoreError::MalformedRecord)?;
        }
    }
    Ok(counts)
}
