use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ProjectRelativePath, RunId, SeatId};
use hull_store::ProjectMutationRound;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A project path that was not restored because it no longer matches the saved after-image.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectUndoConflict {
    pub path: ProjectRelativePath,
    pub reason: String,
}

/// Result of undoing the newest retained mutation round for one project seat.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectUndoResult {
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: Option<RunId>,
    pub tool_round: Option<u64>,
    pub restored_paths: Vec<ProjectRelativePath>,
    pub already_restored_paths: Vec<ProjectRelativePath>,
    pub conflicts: Vec<ProjectUndoConflict>,
    pub message: String,
}

impl Runtime {
    /// Returns the number of installed file snapshots in the newest retained undo round.
    ///
    /// This is metadata-only and does not load file before-images into memory.
    ///
    /// # Errors
    /// Returns an error if the project, Store, or retained round cannot be read.
    pub async fn latest_project_undo_file_count(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<usize>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let rounds = self
            .store_call(move |store| store.project_mutation_rounds_for_undo(project, seat))
            .await?;
        let Some(round) = rounds.first() else {
            return Ok(None);
        };
        let lookup = round.clone();
        let count = self
            .store_call(move |store| store.project_mutation_snapshot_count_for_undo(&lookup))
            .await?;
        Ok(Some(count))
    }

    /// Restores unchanged files from the newest retained project mutation round for a seat.
    ///
    /// Paths changed since their recorded after-image are reported individually and left alone;
    /// other unchanged paths in that round are restored atomically as a group. Shell effects are
    /// outside the snapshot protocol and are never undone.
    ///
    /// # Errors
    /// Returns an error if the project, Store, or snapshot records cannot be read, or if restoring
    /// the clean paths fails.
    pub async fn undo_latest_project_turn(
        &self,
        project: ProjectId,
        seat: SeatId,
        fallback_root: PathBuf,
    ) -> Result<ProjectUndoResult, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let operation = self.begin_project_operation(project).await?;
        let result: Result<ProjectUndoResult, RuntimeError> = async {
            let roster = self.project_roster(project, 1).await?;
            let root = roster.project.root.unwrap_or(fallback_root);
            let rounds = self
                .store_call(move |store| store.project_mutation_rounds_for_undo(project, seat))
                .await?;

            for round in rounds {
                let lookup = round.clone();
                let snapshots = self
                    .store_call(move |store| store.project_mutation_snapshots_for_undo(&lookup))
                    .await?;
                let report = crate::project_apply_patch::restore_project_mutation_snapshots(
                    root.clone(),
                    snapshots,
                    &operation,
                )
                .await
                .map_err(RuntimeError::ProjectUndoFailed)?;
                if report.restored_paths.is_empty()
                    && report.conflicts.is_empty()
                    && !report.already_restored_paths.is_empty()
                {
                    continue;
                }
                return Ok(result_for_round(project, seat, &round, report));
            }

            Ok(ProjectUndoResult {
                project,
                seat,
                run: None,
                tool_round: None,
                restored_paths: Vec::new(),
                already_restored_paths: Vec::new(),
                conflicts: Vec::new(),
                message: "No retained project file changes are available to undo. Shell side effects are not undoable.".to_owned(),
            })
        }
        .await;
        let result = result?;
        operation.complete_without_generation(self).await?;
        Ok(result)
    }
}

fn result_for_round(
    project: ProjectId,
    seat: SeatId,
    round: &ProjectMutationRound,
    report: crate::project_apply_patch::SnapshotRestoreReport,
) -> ProjectUndoResult {
    let message = if report.conflicts.is_empty() {
        format!(
            "Restored {} project file(s). Shell side effects are not undoable.",
            report.restored_paths.len()
        )
    } else {
        format!(
            "Restored {} unchanged project file(s); {} path(s) conflicted and were left untouched. Shell side effects are not undoable.",
            report.restored_paths.len(),
            report.conflicts.len()
        )
    };
    ProjectUndoResult {
        project,
        seat,
        run: Some(round.run),
        tool_round: Some(round.tool_round),
        restored_paths: report.restored_paths,
        already_restored_paths: report.already_restored_paths,
        conflicts: report.conflicts,
        message,
    }
}
