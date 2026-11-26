//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::ProjectCommandError;
use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{ArtifactRef, CommandId, RoutineDefinition, RoutineId, RoutineRevision};
use hull_core::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, Occurrence, RoutineListItem,
    RoutineListPage, RunRoutineNowInput, SetRoutinePausedInput,
};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

pub(crate) struct RoutineListLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub offset: usize,
    pub result: Result<RoutineListPage, ProjectLoadError>,
}

/// A completed routine command for the project selection.
pub(crate) struct RoutineCommandOutcome<T> {
    pub selection: ProjectSelection,
    pub result: Result<T, ProjectCommandError>,
}

/// Result of creating the immutable artifact pins for a routine's authored instruction.
pub(crate) struct RoutineArtifactOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub result: Result<ArtifactRef, ProjectCommandError>,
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

    /// Creates a routine using the input supplied by the view model.
    ///
    /// # Errors
    /// Returns an error if the project scope is wrong, Runtime is stopped, or Store rejects the command.
    pub async fn create_routine(
        &self,
        selection: ProjectSelection,
        input: CreateRoutineInput,
    ) -> RoutineCommandOutcome<()> {
        let result = if selection.project() == self.project
            && input.definition.scope.project() == self.project
        {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.create_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome { selection, result }
    }

    /// Reads the verified instruction for one routine in this project.
    pub async fn load_routine_instruction(
        &self,
        routine: RoutineId,
    ) -> Result<(RoutineRevision, Option<String>), ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = self.project;
        self.run_tracked_read(async move { runtime.routine_instruction(project, routine).await })
            .await
    }

    /// Creates a new immutable routine revision.
    ///
    /// # Errors
    /// Returns an error if the project scope is wrong, Runtime is stopped, or Store rejects the revision.
    pub async fn edit_routine(
        &self,
        selection: ProjectSelection,
        input: EditRoutineInput,
    ) -> RoutineCommandOutcome<()> {
        let result = if selection.project() == self.project
            && input.definition.scope.project() == self.project
        {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.edit_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome { selection, result }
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
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.routine).await?;
                    runtime
                        .set_routine_paused(input)
                        .await
                        .map_err(ProjectCommandError::Runtime)
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result)
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome { selection, result }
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
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.routine).await?;
                    runtime
                        .delete_routine(input)
                        .await
                        .map_err(ProjectCommandError::Runtime)
                })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result)
        } else {
            Err(invalid_routine_project())
        };
        RoutineCommandOutcome { selection, result }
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
    ) -> RoutineCommandOutcome<Occurrence> {
        let result = if selection.project() == self.project {
            let runtime = self.runtime.clone();
            let project = self.project;
            self.executor
                .spawn(async move {
                    ensure_routine_project(&runtime, project, input.occurrence.routine).await?;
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
        RoutineCommandOutcome { selection, result }
    }

    /// Loads one routine page through Runtime, never through Store on the UI thread.
    pub async fn load_routines(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        offset: usize,
    ) -> RoutineListLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return RoutineListLoadOutcome {
                    selection,
                    request,
                    offset,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return RoutineListLoadOutcome {
                    selection,
                    request,
                    offset,
                    result: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };
        let runtime = self.runtime.clone();
        let project = selection.project();
        let task = self.executor.spawn(async move {
            let _guard = guard;
            runtime
                .list_routines(project, offset, ROUTINE_PAGE_SIZE)
                .await
        });
        let result = task
            .await
            .map_err(super::map_join_error)
            .and_then(|result| result.map_err(ProjectLoadError::from));
        RoutineListLoadOutcome {
            selection,
            request,
            offset,
            result,
        }
    }
}

fn log_routine_load_error(error: &ProjectLoadError) {
    let mut cause: &(dyn std::error::Error + 'static) = error;
    loop {
        tracing::warn!(error = %cause, "routine list read failed");
        match cause.source() {
            Some(source) => cause = source,
            None => break,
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
        None => Err(ProjectCommandError::RoutineNotFound),
    }
}

/// Late routine loads are ignored unless both project selection and request match.
#[derive(Default)]
pub(crate) struct RoutinesViewState {
    selection: Option<ProjectSelection>,
    request: Option<CommandId>,
    pub rows: Vec<RoutineDefinition>,
    pub last_runs: HashMap<RoutineId, Option<hull_core::RoutineLastRun>>,
    pub loading: bool,
    pub error: bool,
    pub next_offset: Option<usize>,
    pub paging_state: RoutinePagingState,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum RoutinePagingState {
    #[default]
    Idle,
    Loading,
    Error,
}

impl RoutinesViewState {
    pub fn begin(&mut self, selection: ProjectSelection, request: CommandId) {
        self.selection = Some(selection);
        self.request = Some(request);
        self.rows.clear();
        self.last_runs.clear();
        self.loading = true;
        self.error = false;
        self.next_offset = None;
        self.paging_state = RoutinePagingState::Idle;
    }

    pub fn apply(&mut self, outcome: RoutineListLoadOutcome) -> bool {
        if self.selection != Some(outcome.selection) || self.request != Some(outcome.request) {
            return false;
        }
        self.loading = false;
        match outcome.result {
            Ok(page) => {
                self.append_routines(page.routines);
                self.next_offset = page.next_offset;
                self.error = false;
            }
            Err(error) => {
                log_routine_load_error(&error);
                self.error = true;
            }
        }
        true
    }

    pub fn begin_more(&mut self, selection: ProjectSelection) -> Option<(CommandId, usize)> {
        if self.selection != Some(selection)
            || self.loading
            || self.paging_state == RoutinePagingState::Loading
        {
            return None;
        }
        let request = self.request?;
        let offset = self.next_offset?;
        self.paging_state = RoutinePagingState::Loading;
        Some((request, offset))
    }

    pub fn apply_more(&mut self, outcome: RoutineListLoadOutcome) -> bool {
        if self.selection != Some(outcome.selection)
            || self.request != Some(outcome.request)
            || self.next_offset != Some(outcome.offset)
            || self.paging_state != RoutinePagingState::Loading
        {
            return false;
        }
        match outcome.result {
            Ok(page) => {
                self.append_routines(page.routines);
                self.next_offset = page.next_offset;
                self.paging_state = RoutinePagingState::Idle;
            }
            Err(error) => {
                log_routine_load_error(&error);
                self.paging_state = RoutinePagingState::Error;
            }
        }
        true
    }

    fn append_routines(&mut self, routines: Vec<RoutineListItem>) {
        let mut seen = self.rows.iter().map(|row| row.id).collect::<HashSet<_>>();
        for item in routines {
            if item.deleted_at.is_some() || !seen.insert(item.definition.id) {
                continue;
            }
            self.last_runs.insert(item.definition.id, item.last_run);
            self.rows.push(item.definition);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectId;
    use hull_core::RoutineListItem;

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
            offset: 0,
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
        let last_run = hull_core::RoutineLastRun {
            project: selection.project(),
            routine: current.definition.id,
            occurrence: hull_core::OccurrenceId::new(),
            task: hull_core::TaskId::new(),
            state: hull_core::RoutineLastRunState::Ok,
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
            offset: 0,
            result: Ok(RoutineListPage {
                routines: vec![current, duplicate, deleted],
                next_offset: None,
            }),
        }));

        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].work.outcome, "Current");
        assert_eq!(state.last_runs.get(&current_id), Some(&Some(last_run)));
    }

    fn routine_item(id: RoutineId, outcome: &str) -> RoutineListItem {
        use hull_core::{
            ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectRelativePath,
            Recurrence, RoutineRevision, Scope, SeatId, Timestamp,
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
                        integrity_commitment: None,
                    },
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
