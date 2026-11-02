//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::ProjectCommandError;
use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, RoutineDefinition, RoutineId};
use hull_runtime::{AuthoredRoutineInput, RoutineNextRunPreview};
use hull_runtime::{
    CommitReceipt, CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineListPage,
    RunRoutineNowInput, RunRoutineNowOutcome, SetRoutinePausedInput,
};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

pub(crate) struct RoutinePageLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub offset: usize,
    pub result: Result<RoutineListPage, ProjectLoadError>,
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
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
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
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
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
    ) -> RoutineCommandOutcome<CommitReceipt> {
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
    ) -> RoutineCommandOutcome<CommitReceipt> {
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

    /// Loads one bounded page through Runtime, never through Store on the UI thread.
    pub async fn load_routines(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        offset: usize,
    ) -> RoutinePageLoadOutcome {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return RoutinePageLoadOutcome {
                    selection,
                    request,
                    offset,
                    result: Err(ProjectLoadError::Busy),
                };
            }
            ReadAdmission::Closed => {
                return RoutinePageLoadOutcome {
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
        RoutinePageLoadOutcome {
            selection,
            request,
            offset,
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

/// Screen state keeps pagination global to the selected project and distinguishes load failures
/// from an empty result. Late pages are ignored unless both project selection and request match.
#[derive(Default)]
pub(crate) struct RoutinesViewState {
    selection: Option<ProjectSelection>,
    request: Option<CommandId>,
    pub rows: Vec<RoutineDefinition>,
    pub last_runs: HashMap<RoutineId, Option<hull_runtime::RoutineLastRun>>,
    pub next_offset: Option<usize>,
    pub previews: HashMap<RoutineId, Result<RoutineNextRunPreview, ProjectLoadError>>,
    preview_requests: HashMap<RoutineId, CommandId>,
    pub loading: bool,
    pub error: bool,
}

impl RoutinesViewState {
    pub fn begin(&mut self, selection: ProjectSelection, request: CommandId) {
        self.begin_page(selection, request, 0);
    }

    pub fn begin_page(&mut self, selection: ProjectSelection, request: CommandId, offset: usize) {
        let reset = self.selection != Some(selection) || offset == 0;
        self.selection = Some(selection);
        self.request = Some(request);
        if reset {
            self.rows.clear();
            self.last_runs.clear();
            self.next_offset = None;
            self.previews.clear();
            self.preview_requests.clear();
        }
        self.loading = true;
        self.error = false;
    }

    pub fn apply(&mut self, outcome: RoutinePageLoadOutcome) -> bool {
        if self.selection != Some(outcome.selection) || self.request != Some(outcome.request) {
            return false;
        }
        self.loading = false;
        match outcome.result {
            Ok(page) => {
                self.merge_page(outcome.offset, page);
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

    fn merge_page(&mut self, offset: usize, page: RoutineListPage) {
        if offset == 0 {
            self.rows.clear();
        }
        let mut seen: HashSet<RoutineId> = self.rows.iter().map(|row| row.id).collect();
        for item in page.routines {
            if item.deleted_at.is_some() || !seen.insert(item.definition.id) {
                continue;
            }
            self.last_runs.insert(item.definition.id, item.last_run);
            self.rows.push(item.definition);
        }
        self.next_offset = page.next_offset;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectId;
    use hull_runtime::RoutineListItem;

    #[test]
    fn project_switch_discards_a_late_routine_page() {
        let mut state = RoutinesViewState::default();
        let current = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let old_selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let request = CommandId::new();
        state.begin(current, request);
        let outcome = RoutinePageLoadOutcome {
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
    fn loading_a_later_page_preserves_rows_and_uses_the_store_offset() {
        let mut state = RoutinesViewState::default();
        let selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let first = routine_item(RoutineId::new(), "First");
        state.begin(selection, CommandId::new());
        assert!(state.apply(RoutinePageLoadOutcome {
            selection,
            request: state.request.unwrap(),
            offset: 0,
            result: Ok(RoutineListPage {
                routines: vec![first],
                next_offset: Some(1),
            }),
        }));

        let mut second = routine_item(RoutineId::new(), "Second");
        let last_run = hull_runtime::RoutineLastRun {
            state: hull_runtime::RoutineLastRunState::Ok,
            at: hull_core::Timestamp::now(),
        };
        second.last_run = Some(last_run);
        let second_id = second.definition.id;
        let request = CommandId::new();
        state.begin_page(selection, request, 1);
        assert_eq!(state.rows.len(), 1);
        assert!(state.apply(RoutinePageLoadOutcome {
            selection,
            request,
            offset: 1,
            result: Ok(RoutineListPage {
                routines: vec![second],
                next_offset: None,
            }),
        }));

        assert_eq!(state.rows.len(), 2);
        assert_eq!(state.rows[0].work.outcome, "First");
        assert_eq!(state.rows[1].work.outcome, "Second");
        assert_eq!(state.last_runs.get(&second_id), Some(&Some(last_run)));
        assert_eq!(state.next_offset, None);
    }

    #[test]
    fn failed_later_page_preserves_selection_and_retry_recovers_without_duplicates() {
        let mut state = RoutinesViewState::default();
        let selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let first = routine_item(RoutineId::new(), "First");
        let first_definition = first.definition.clone();
        state.begin(selection, CommandId::new());
        let first_request = state.request.expect("initial load request exists");
        assert!(state.apply(RoutinePageLoadOutcome {
            selection,
            request: first_request,
            offset: 0,
            result: Ok(RoutineListPage {
                routines: vec![first],
                next_offset: Some(1),
            }),
        }));

        let failed_request = CommandId::new();
        state.begin_page(selection, failed_request, 1);
        assert!(state.apply(RoutinePageLoadOutcome {
            selection,
            request: failed_request,
            offset: 1,
            result: Err(ProjectLoadError::from(
                hull_runtime::RuntimeError::ShuttingDown,
            )),
        }));
        assert!(!state.loading);
        assert!(state.error);
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].work.outcome, "First");
        assert_eq!(state.next_offset, Some(1));
        assert_eq!(state.selection, Some(selection));

        let second = routine_item(RoutineId::new(), "Second");
        let retry_request = CommandId::new();
        state.begin_page(selection, retry_request, 1);
        assert!(state.apply(RoutinePageLoadOutcome {
            selection,
            request: retry_request,
            offset: 1,
            result: Ok(RoutineListPage {
                routines: vec![
                    RoutineListItem {
                        definition: first_definition,
                        deleted_at: None,
                        last_run: None,
                    },
                    second,
                ],
                next_offset: None,
            }),
        }));

        assert!(!state.loading);
        assert!(!state.error);
        assert_eq!(state.rows.len(), 2);
        assert_eq!(state.rows[0].work.outcome, "First");
        assert_eq!(state.rows[1].work.outcome, "Second");
        assert_eq!(state.next_offset, None);
        assert_eq!(state.selection, Some(selection));
    }

    #[test]
    fn retrying_failed_preview_ignores_stale_completion() {
        let mut state = RoutinesViewState::default();
        let selection = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let routine = RoutineId::new();
        state.begin(selection, CommandId::new());

        let failed_request = CommandId::new();
        assert!(state.begin_preview(selection, routine, failed_request));
        assert!(state.apply_preview(RoutinePreviewLoadOutcome {
            selection,
            request: failed_request,
            routine,
            result: Err(ProjectLoadError::Busy),
        }));

        let retry_request = CommandId::new();
        assert!(state.begin_preview(selection, routine, retry_request));
        assert!(!state.previews.contains_key(&routine));
        assert!(!state.apply_preview(RoutinePreviewLoadOutcome {
            selection,
            request: failed_request,
            routine,
            result: Ok(RoutineNextRunPreview::Unavailable),
        }));
        assert!(state.apply_preview(RoutinePreviewLoadOutcome {
            selection,
            request: retry_request,
            routine,
            result: Ok(RoutineNextRunPreview::Unavailable),
        }));
        assert!(matches!(
            state.previews.get(&routine),
            Some(Ok(RoutineNextRunPreview::Unavailable))
        ));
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
