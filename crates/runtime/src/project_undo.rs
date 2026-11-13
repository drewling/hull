use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, ProjectRelativePath, RunId, SeatId};
use serde::{Deserialize, Serialize};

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
    /// Restores unchanged files from the newest retained project mutation round for a seat.
    ///
    /// Paths changed since their recorded after-image are reported individually and left alone.
    /// Each clean path is replaced atomically, but a later failure can leave a partial restore.
    /// If the caller is dropped, the outcome may be unknown; inspect files before another undo,
    /// which may select an older round. Shell effects are never undone.
    ///
    /// # Errors
    /// Returns an error if the project, Store, or snapshot records cannot be read, or if restoring
    /// the clean paths fails.
    pub async fn undo_latest_project_turn(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<ProjectUndoResult, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let mut admission = self.project_write_lock(project).await;
        let roster = self.project_roster(project, 1).await?;
        let root = roster.project.root;
        let rounds = self
            .store_call(move |store| store.project_mutation_rounds_for_undo(project, seat))
            .await?;

        for round in rounds {
            let lookup = round.clone();
            let snapshots = self
                .store_call(move |store| store.project_mutation_snapshots_for_undo(&lookup))
                .await?;
            let restore_root = root.clone();
            // Keep the gate with the tracked worker if the caller drops while restoration runs.
            let (report, held_admission) = self
                .blocking_call(move || {
                    crate::project_apply_patch::restore_project_mutation_snapshots(
                        &restore_root,
                        snapshots,
                    )
                    .map(|report| (report, admission))
                    .map_err(RuntimeError::ProjectUndoFailed)
                })
                .await?;
            admission = held_admission;
            if report.restored_paths.is_empty()
                && report.conflicts.is_empty()
                && !report.already_restored_paths.is_empty()
            {
                continue;
            }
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
            return Ok(ProjectUndoResult {
                project,
                seat,
                run: Some(round.run),
                tool_round: Some(round.tool_round),
                restored_paths: report.restored_paths,
                already_restored_paths: report.already_restored_paths,
                conflicts: report.conflicts,
                message,
            });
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
}
