//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::ProjectCommandError;
use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, RoutineDefinition, RoutineId};
use hull_runtime::{AuthoredRoutineInput, RoutineNextRunPreview};
use hull_runtime::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineListItem, RunRoutineNowInput,
    RunRoutineNowOutcome, SetRoutinePausedInput,
};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

pub(crate) struct RoutineListLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub result: Result<Vec<RoutineListItem>, ProjectLoadError>,
}

pub(crate) struct RoutinePreviewLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub routine: RoutineId,
    pub result: Result<RoutineNextRunPreview, ProjectLoadError>,
}

/// A completed routine command, correlated to both the project selection and immutable command ID.
pub(crate) struct RoutineCommandOutcome<T> {
    pub selection: ProjectSelection,
    pub command_id: CommandId,
    pub result: Result<T, ProjectCommandError>,
}

/// Result of creating the immutable artifact pins for a routine's authored instruction.
pub(crate) struct RoutineArtifactOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub result: Result<AuthoredRoutineInput, ProjectCommandError>,
}

impl RuntimeProjectData {
    /// Creates an immutable work-input artifact for a routine instruction off the UI thread.
    ///
    /// # Errors
    /// Returns an error if Runtime is stopped, the project selection does not match this adapter,
    /// or the instruction cannot be written as a pinned artifact.
    pub async fn author_routine_input(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        instruction: String,
    ) -> RoutineArtifactOutcome {
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move {
                    runtime
                        .author_routine_input(selection.project(), instruction)
                        .await
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(ProjectCommandError::Runtime(
                hull_runtime::RuntimeError::InvalidProjectCommand,
            ))
        };
        RoutineArtifactOutcome {
            selection,
            request,
            result,
        }
    }

    /// Creates a routine using the exact frozen input and command ID supplied by the view model.
    ///
    /// # Errors
    /// Returns an error if the project scope is wrong, Runtime is stopped, or Store rejects the command.
    pub async fn create_routine(
        &self,
        selection: ProjectSelection,
        input: CreateRoutineInput,
    ) -> RoutineCommandOutcome<()> {
        let command_id = input.command_id;
        let result = if selection.project() == self.project
            && input.definition.scope.project() == self.project
        {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.create_routine(input).await.map(|_| ()) })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Creates a new immutable routine revision using the exact frozen input and command ID.
    ///
    /// # Errors
    /// Returns an error if the project scope is wrong, Runtime is stopped, or Store rejects the revision.
    pub async fn edit_routine(
        &self,
        selection: ProjectSelection,
        input: EditRoutineInput,
    ) -> RoutineCommandOutcome<()> {
        let command_id = input.command_id;
        let result = if selection.project() == self.project
            && input.definition.scope.project() == self.project
        {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.edit_routine(input).await.map(|_| ()) })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Pauses or resumes one routine, requiring that it belongs to the selected project.
    ///
    /// # Errors
    /// Returns an error if the selection is stale, the routine is outside the project, Runtime is
    /// stopped, or Store rejects the revision transition.
    pub async fn set_routine_paused(
        &self,
        selection: ProjectSelection,
        input: SetRoutinePausedInput,
    ) -> RoutineCommandOutcome<()> {
        let command_id = input.command_id;
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.routine).await?;
                    runtime
                        .set_routine_paused(input)
                        .await
                        .map(|_| ())
                        .map_err(ProjectCommandError::Runtime)
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result)
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Soft-deletes one routine, requiring that it belongs to the selected project.
    ///
    /// # Errors
    /// Returns an error if the selection is stale, the routine is outside the project, Runtime is
    /// stopped, or Store rejects the revision transition.
    pub async fn delete_routine(
        &self,
        selection: ProjectSelection,
        input: DeleteRoutineInput,
    ) -> RoutineCommandOutcome<()> {
        let command_id = input.command_id;
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.routine).await?;
                    runtime
                        .delete_routine(input)
                        .await
                        .map(|_| ())
                        .map_err(ProjectCommandError::Runtime)
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result)
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Queues one explicit Run now command without changing the routine's recurring enabled state.
    ///
    /// # Errors
    /// Returns an error if the selection is stale, the routine is outside the project, Runtime is
    /// stopped, or Store rejects the revision or immutable command payload.
    pub async fn run_routine_now(
        &self,
        selection: ProjectSelection,
        input: RunRoutineNowInput,
    ) -> RoutineCommandOutcome<RunRoutineNowOutcome> {
        let command_id = input.command_id;
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.routine).await?;
                    runtime
                        .run_routine_now(input)
                        .await
                        .map_err(ProjectCommandError::Runtime)
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result)
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Loads every routine through Runtime, never through Store on the UI thread.
    pub async fn load_routines(
        &self,
        selection: ProjectSelection,
        request: CommandId,
    ) -> RoutineListLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return RoutineListLoadOutcome {
                    selection,
                    request,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return RoutineListLoadOutcome {
                    selection,
                    request,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let mut routines = Vec::new();
            let mut offset = 0;
            loop {
                let page = runtime
                    .list_routines(project, offset, ROUTINE_PAGE_SIZE)
                    .await?;
                routines.extend(page.routines);
                let Some(next_offset) = page.next_offset else {
                    break;
                };
                offset = next_offset;
            }
            Ok::<_, hull_runtime::RuntimeError>(routines)
        });
        let result = task
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        RoutineListLoadOutcome {
            selection,
            request,
            result,
        }
    }

    /// Loads the persisted, revision-pinned next-run projection for one routine.
    pub async fn load_routine_preview(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        routine: RoutineId,
    ) -> RoutinePreviewLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return RoutinePreviewLoadOutcome {
                    selection,
                    request,
                    routine,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return RoutinePreviewLoadOutcome {
                    selection,
                    request,
                    routine,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            runtime.preview_routine_next(project, routine).await
        });
        let result = task
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        RoutinePreviewLoadOutcome {
            selection,
            request,
            routine,
            result,
        }
    }
}

fn invalid_routine_project() -> ProjectCommandError {
    ProjectCommandError::Runtime(hull_runtime::RuntimeError::InvalidProjectCommand)
}

async fn ensure_routine_project(
    runtime: &hull_runtime::Runtime,
    project: hull_core::ProjectId,
    routine: RoutineId,
) -> Result<(), ProjectCommandError> {
    match runtime
        .routine(project, routine)
        .await
        .map_err(ProjectCommandError::Runtime)?
    {
        Some(_) => Ok(()),
        None => Err(ProjectCommandError::Runtime(
            hull_runtime::RuntimeError::Store(hull_runtime::StoreError::RoutineNotFound),
        )),
    }
}

/// Late routine loads are ignored unless both project selection and request match.
#[derive(Default)]
pub(crate) struct RoutinesViewState {
    selection: Option<ProjectSelection>,
    request: Option<CommandId>,
    pub rows: Vec<RoutineDefinition>,
    pub last_runs: HashMap<RoutineId, Option<hull_runtime::RoutineLastRun>>,
    pub previews: HashMap<RoutineId, Result<RoutineNextRunPreview, ProjectLoadError>>,
    preview_requests: HashMap<RoutineId, CommandId>,
    pub loading: bool,
    pub error: bool,
}

impl RoutinesViewState {
    pub fn begin(&mut self, selection: ProjectSelection, request: CommandId) {
        self.selection = Some(selection);
        self.request = Some(request);
        self.rows.clear();
        self.last_runs.clear();
        self.previews.clear();
        self.preview_requests.clear();
        self.loading = true;
        self.error = false;
    }

    pub fn apply(&mut self, outcome: RoutineListLoadOutcome) -> bool {
        if self.selection != Some(outcome.selection) || self.request != Some(outcome.request) {
            return false;
        }
        self.loading = false;
        match outcome.result {
            Ok(routines) => {
                let mut seen = HashSet::new();
                for item in routines {
                    if item.deleted_at.is_some() || !seen.insert(item.definition.id) {
                        continue;
                    }
                    self.last_runs.insert(item.definition.id, item.last_run);
                    self.rows.push(item.definition);
                }
                self.error = false;
            }
            Err(_) => self.error = true,
        }
        true
    }

    pub fn begin_preview(
        &mut self,
        selection: ProjectSelection,
        routine: RoutineId,
        request: CommandId,
    ) -> bool {
        if self.selection != Some(selection) {
            return false;
        }
        self.previews.remove(&routine);
        self.preview_requests.insert(routine, request);
        true
    }

    pub fn apply_preview(&mut self, outcome: RoutinePreviewLoadOutcome) -> bool {
        if self.selection != Some(outcome.selection)
            || self.preview_requests.get(&outcome.routine) != Some(&outcome.request)
        {
            return false;
        }
        self.preview_requests.remove(&outcome.routine);
        self.previews.insert(outcome.routine, outcome.result);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectId;
    use hull_runtime::RoutineListItem;

    #[test]
    fn project_switch_discards_a_late_routine_load() {
        let mut state = RoutinesViewState::default();
        let current = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let old_selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let request = CommandId::new();
        state.begin(current, request);
        let outcome = RoutineListLoadOutcome {
            selection: old_selection,
            request,
            result: Err(ProjectLoadError::from(
                hull_runtime::RuntimeError::ShuttingDown,
            )),
        };

        assert!(!state.apply(outcome));
        assert!(state.loading);
        assert!(!state.error);
    }

    #[test]
    fn routine_list_skips_deleted_and_duplicate_rows_and_keeps_last_run_metadata() {
        let mut state = RoutinesViewState::default();
        let selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let mut current = routine_item(RoutineId::new(), "Current");
        let last_run = hull_runtime::RoutineLastRun {
            project: selection.project(),
            routine: current.definition.id,
            occurrence: hull_core::OccurrenceId::new(),
            task: hull_core::TaskId::new(),
            obligation: hull_core::QueueItemId::new(),
            run: hull_core::RunId::new(),
            state: hull_runtime::RoutineLastRunState::Ok,
            at: hull_core::Timestamp::now(),
        };
        let current_id = current.definition.id;
        current.last_run = Some(last_run);
        let duplicate = routine_item(current_id, "Duplicate");
        let mut deleted = routine_item(RoutineId::new(), "Deleted");
        deleted.deleted_at = Some(hull_core::Timestamp::now());
        let request = CommandId::new();
        state.begin(selection, request);
        assert!(state.apply(RoutineListLoadOutcome {
            selection,
            request,
            result: Ok(vec![current, duplicate, deleted]),
        }));

        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].work.outcome, "Current");
        assert_eq!(state.last_runs.get(&current_id), Some(&Some(last_run)));
    }

    #[test]
    fn failed_routine_list_load_can_be_retried() {
        let mut state = RoutinesViewState::default();
        let selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let failed_request = CommandId::new();
        state.begin(selection, failed_request);
        assert!(state.apply(RoutineListLoadOutcome {
            selection,
            request: failed_request,
            result: Err(ProjectLoadError::from(
                hull_runtime::RuntimeError::ShuttingDown,
            )),
        }));
        assert!(!state.loading);
        assert!(state.error);
        assert_eq!(state.rows.as_slice(), &[]);
        assert_eq!(state.selection, Some(selection));

        let retry_request = CommandId::new();
        let routine = routine_item(RoutineId::new(), "Routine");
        state.begin(selection, retry_request);
        assert!(state.apply(RoutineListLoadOutcome {
            selection,
            request: retry_request,
            result: Ok(vec![routine]),
        }));

        assert!(!state.loading);
        assert!(!state.error);
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].work.outcome, "Routine");
        assert_eq!(state.selection, Some(selection));
    }

    fn routine_item(id: RoutineId, outcome: &str) -> RoutineListItem {
        use hull_core::{
            ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectRelativePath,
            Recurrence, RoutineRevision, Scope, SeatId, SourceRevision, Timestamp,
        };
        let path = ProjectRelativePath::new("project/routine.json").unwrap();
        RoutineListItem {
            definition: RoutineDefinition {
                id,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(ProjectId::new(), None, None).unwrap(),
                target: SeatId::new(),
                work: PinnedRoutineWork {
                    outcome: outcome.to_owned(),
                    done_condition: "verified".to_owned(),
                    payload: ArtifactRef {
                        path: path.clone(),
                        content_hash: ContentHash::sha256(outcome.as_bytes()),
                        media_type: Some("application/json".to_owned()),
                    },
                    source_revision: SourceRevision::new(
                        path,
                        ContentHash::sha256(outcome.as_bytes()),
                    ),
                },
                recurrence: Recurrence::OneOff {
                    at: Timestamp::now(),
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
            deleted_at: None,
            last_run: None,
        }
    }
}
