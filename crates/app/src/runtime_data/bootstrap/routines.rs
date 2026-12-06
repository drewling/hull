//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::ProjectCommandError;
use super::{ProjectLoadError, ProjectSelection, RuntimeProjectData};
use hull_core::{ArtifactRef, CommandId, RoutineDefinition, RoutineId, RoutineRevision};
use hull_core::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, Occurrence, RoutineListItem,
    RoutineListPage, SetRoutinePausedInput,
};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

pub(crate) struct RoutineListLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub result: Result<RoutineListPage, ProjectLoadError>,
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
    ) -> Result<(), ProjectCommandError> {
        if selection.project() == self.project && input.definition.scope.project() == self.project {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.create_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
        }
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
    ) -> Result<(), ProjectCommandError> {
        if selection.project() == self.project && input.definition.scope.project() == self.project {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.edit_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
        } else {
            Err(invalid_routine_project())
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
    ) -> Result<(), ProjectCommandError> {
        if selection.project() == self.project {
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
    ) -> Result<(), ProjectCommandError> {
        if selection.project() == self.project {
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
        input: Occurrence,
    ) -> Result<Occurrence, ProjectCommandError> {
        if selection.project() == self.project {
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
        }
    }

    /// Loads one routine page through Runtime, never through Store on the UI thread.
    pub async fn load_routines(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        offset: usize,
    ) -> RoutineListLoadOutcome {
        let runtime = self.runtime.clone();
        let project = selection.project();
        let read = async move {
            runtime
                .list_routines(project, offset, ROUTINE_PAGE_SIZE)
                .await
        };
        let result = if offset == 0 {
            self.tracker.run_read(&self.executor, read).await
        } else {
            self.tracker.try_read(&self.executor, read).await
        }
        .map_err(ProjectLoadError::from)
        .and_then(|result| result.map_err(ProjectLoadError::from));
        RoutineListLoadOutcome {
            selection,
            request,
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
    Error(std::rc::Rc<()>),
}

impl RoutinesViewState {
    pub(crate) fn failed_initial_request(&self, selection: ProjectSelection) -> Option<CommandId> {
        self.request.filter(|_| {
            self.selection == Some(selection) && self.error && !self.loading && self.rows.is_empty()
        })
    }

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

    pub(crate) fn request(&self) -> Option<CommandId> {
        self.request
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
                self.paging_state = RoutinePagingState::Error(std::rc::Rc::new(()));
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
