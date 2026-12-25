use crate::{Store, StoreError};
use hull_core::{
    MissionId, MissionTaskState, ProjectId, ProjectMission, ProjectMissionSnapshot,
    ProjectMissionTask, ProjectSlice, SliceId,
};
use rusqlite::{TransactionBehavior, params};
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
            load_tasks(&transaction, project, &mut missions)?;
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
                tasks: Vec::new(),
            })
            .collect()
    })
}

/// Adds each mission's assignments, oldest first. Cancelled work and replies are left out.
fn load_tasks(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    missions: &mut [ProjectMission],
) -> Result<(), StoreError> {
    let mut statement = transaction.prepare(
        "SELECT t.rowid,t.id,t.revision,t.outcome_declared_at,t.outcome_revision,
                octet_length(t.outcome_result),t.outcome_source_task_id,t.outcome_actor_json,
                t.outcome_declared_at,t.mission_id,t.slice_id,t.outcome_path_context,
                t.title,t.owner,seats.name,t.state,
                EXISTS(SELECT 1 FROM decisions WHERE origin_task_id=t.id AND state='open'),
                (SELECT state FROM runs WHERE task_id=t.id ORDER BY rowid DESC LIMIT 1),
                COALESCE(t.outcome_declared_at,
                    (SELECT MAX(COALESCE(ended_at,started_at)) FROM runs WHERE task_id=t.id))
         FROM tasks t LEFT JOIN seats ON seats.id=t.owner
         WHERE t.project_id=?1 AND t.mission_id IS NOT NULL AND t.state<>'cancelled'
           AND NOT (t.reply_message_id IS NOT NULL
               AND t.reply_message_id IS json_extract(t.input_json,'$[0].id'))
         ORDER BY t.rowid",
    )?;
    let mut rows = statement.query(params![project.to_string()])?;
    while let Some(row) = rows.next()? {
        let mission: MissionId = crate::parse_id(&row.get::<_, String>(9)?)?;
        let Some(mission) = missions.iter_mut().find(|item| item.id == mission) else {
            continue;
        };
        let done = row.get::<_, String>(15)? == "completed";
        let run: Option<String> = row.get(17)?;
        let state = if done {
            MissionTaskState::Done
        } else if row.get::<_, bool>(16)? {
            MissionTaskState::WaitingOnYou
        } else {
            match run.as_deref() {
                Some("running" | "completed") => MissionTaskState::Working,
                Some("failed" | "interrupted") => MissionTaskState::Failed,
                _ => MissionTaskState::NotStarted,
            }
        };
        let result = if done && row.get::<_, Option<i64>>(4)?.is_some() {
            let columns: crate::project_completed_work::CompletedWorkRow = (
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            );
            Some(crate::project_completed_work::parse_completed_work_row(
                transaction,
                project,
                columns,
            )?)
        } else {
            None
        };
        mission.tasks.push(ProjectMissionTask {
            id: crate::parse_id(&row.get::<_, String>(1)?)?,
            title: row.get(12)?,
            owner: row
                .get::<_, Option<String>>(13)?
                .as_deref()
                .map(crate::parse_id)
                .transpose()?,
            owner_name: row.get(14)?,
            state,
            moved_at: row
                .get::<_, Option<String>>(18)?
                .as_deref()
                .map(crate::parse_timestamp)
                .transpose()?,
            result,
        });
    }
    Ok(())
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
