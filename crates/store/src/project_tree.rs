use crate::{Store, StoreError};
use hull_core::{
    MissionId, ProjectId, ProjectMission, ProjectMissionSnapshot, ProjectSlice, SliceId,
};
use rusqlite::TransactionBehavior;
use std::collections::HashMap;

impl Store {
    /// Reads the project's mission tree and current user-routed open-decision counts atomically.
    ///
    /// Mission and slice order follows their durable insertion order. Counts are derived from the
    /// latest decision snapshot in the same transaction, so answered or rerouted decisions
    /// do not remain visible after a restart.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Project(crate::ProjectErrorKind::NotFound)`] when the project does not exist, or a Store error
    /// when persisted data cannot be read or decoded.
    pub fn project_mission_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectMissionSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::validate_project_exists(&transaction, project)?;

            let mut missions = load_missions(&transaction, project)?;
            let counts = load_needs_you_counts(&transaction, project)?;
            for mission in &mut missions {
                let mut mission_count =
                    counts.mission_direct.get(&mission.id).copied().unwrap_or(0);
                for slice in &mut mission.slices {
                    slice.needs_you_count = counts.slice.get(&slice.id).copied().unwrap_or(0);
                    mission_count = mission_count.checked_add(slice.needs_you_count).ok_or(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    )?;
                }
                mission.needs_you_count = mission_count;
            }
            transaction.commit()?;
            Ok(ProjectMissionSnapshot { project, missions })
        })
    }
}

fn load_missions(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
) -> Result<Vec<ProjectMission>, StoreError> {
    crate::team_definition::load_active_missions(transaction, project).map(|missions| {
        missions
            .into_iter()
            .map(|mission| ProjectMission {
                id: mission.id,
                name: mission.name,
                goal: mission.goal,
                done_condition: mission.done_condition,
                needs_you_count: 0,
                slices: mission
                    .slices
                    .into_iter()
                    .map(|slice| ProjectSlice {
                        id: slice.id,
                        name: slice.name,
                        needs_you_count: 0,
                    })
                    .collect(),
            })
            .collect()
    })
}

#[derive(Default)]
struct NeedsYouCounts {
    mission_direct: HashMap<MissionId, u64>,
    slice: HashMap<SliceId, u64>,
}

fn load_needs_you_counts(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
) -> Result<NeedsYouCounts, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT mission_id,slice_id,COUNT(*) FROM decisions
         WHERE project_id=?1 AND state='open' AND mission_id IS NOT NULL
         GROUP BY mission_id,slice_id",
    )?;
    let mut rows = statement.query([project.to_string()])?;
    let mut counts = NeedsYouCounts::default();
    while let Some(row) = rows.next()? {
        let mission = crate::parse_id(&row.get::<_, String>(0)?)?;
        let slice: Option<String> = row.get(1)?;
        let count = u64::try_from(row.get::<_, i64>(2)?)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
        let value = if let Some(slice) = slice {
            counts.slice.entry(crate::parse_id(&slice)?).or_default()
        } else {
            counts.mission_direct.entry(mission).or_default()
        };
        *value = value.checked_add(count).ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    }
    Ok(counts)
}
