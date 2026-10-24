//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::ProjectCommandError;
use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, RoutineDefinition, RoutineId};
use hull_runtime::{AuthoredRoutineInput, RoutineNextRunPreview};
use hull_store::{
    CommitReceipt, CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineListItem,
    RoutineListPage, RunRoutineNowInput, RunRoutineNowOutcome, SetRoutinePausedInput,
};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

#[expect(dead_code, reason = "Consumed by the Routines screen view model")]
pub(crate) struct RoutinePageLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub offset: usize,
    pub result: Result<RoutineListPage, ProjectLoadError>,
}

#[expect(dead_code, reason = "Consumed by the Routines screen view model")]
pub(crate) struct RoutinePreviewLoadOutcome {
    pub selection: ProjectSelection,
    pub request: CommandId,
    pub routine: RoutineId,
    pub result: Result<RoutineNextRunPreview, ProjectLoadError>,
}

/// A completed routine command, correlated to both the project selection and immutable command ID.
#[expect(dead_code, reason = "Consumed by the Routines screen view model")]
pub(crate) struct RoutineCommandOutcome<T> {
    pub selection: ProjectSelection,
    pub command_id: CommandId,
    pub result: Result<T, ProjectCommandError>,
}

/// Result of creating the immutable artifact pins for a routine's authored instruction.
#[expect(dead_code, reason = "Consumed by the Routines screen view model")]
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn author_routine_input(
        &self,
        selection: ProjectSelection,
        request: CommandId,
        instruction: String,
    ) -> RoutineArtifactOutcome {
        let result = if selection.project() != self.project {
            Err(ProjectCommandError::Runtime(
                hull_runtime::RuntimeError::InvalidProjectCommand,
            ))
        } else {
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn create_routine(
        &self,
        selection: ProjectSelection,
        input: CreateRoutineInput,
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
        let result = if selection.project() != self.project
            || input.definition.scope.project() != self.project
        {
            Err(invalid_routine_project())
        } else {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.create_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn edit_routine(
        &self,
        selection: ProjectSelection,
        input: EditRoutineInput,
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
        let result = if selection.project() != self.project
            || input.definition.scope.project() != self.project
        {
            Err(invalid_routine_project())
        } else {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.edit_routine(input).await })
                .await
                .map_err(|_| ProjectCommandError::ExecutorStopped)
                .and_then(|result| result.map_err(ProjectCommandError::Runtime))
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn set_routine_paused(
        &self,
        selection: ProjectSelection,
        input: SetRoutinePausedInput,
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
        let result = if selection.project() != self.project {
            Err(invalid_routine_project())
        } else {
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn delete_routine(
        &self,
        selection: ProjectSelection,
        input: DeleteRoutineInput,
    ) -> RoutineCommandOutcome<CommitReceipt> {
        let command_id = input.command_id;
        let result = if selection.project() != self.project {
            Err(invalid_routine_project())
        } else {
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
    pub async fn run_routine_now(
        &self,
        selection: ProjectSelection,
        input: RunRoutineNowInput,
    ) -> RoutineCommandOutcome<RunRoutineNowOutcome> {
        let command_id = input.command_id;
        let result = if selection.project() != self.project {
            Err(invalid_routine_project())
        } else {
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
        };
        RoutineCommandOutcome {
            selection,
            command_id,
            result,
        }
    }

    /// Loads one bounded page through Runtime, never through Store on the UI thread.
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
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
    #[allow(dead_code, reason = "Consumed by the Routines screen view model")]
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
            hull_runtime::RuntimeError::Store(hull_store::StoreError::RoutineNotFound),
        )),
    }
}

/// Screen state keeps pagination global to the selected project and distinguishes load failures
/// from an empty result. Late pages are ignored unless both project selection and request match.
#[expect(dead_code, reason = "Consumed by the Routines screen view model")]
#[derive(Default)]
pub(crate) struct RoutinesViewState {
    selection: Option<ProjectSelection>,
    request: Option<CommandId>,
    pub rows: Vec<RoutineDefinition>,
    pub next_offset: Option<usize>,
    pub previews: HashMap<RoutineId, Result<RoutineNextRunPreview, ProjectLoadError>>,
    preview_requests: HashMap<RoutineId, CommandId>,
    pub loading: bool,
    pub error: bool,
}

impl RoutinesViewState {
    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
    pub fn begin(&mut self, selection: ProjectSelection, request: CommandId) {
        self.begin_page(selection, request, 0);
    }

    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
    pub fn begin_page(&mut self, selection: ProjectSelection, request: CommandId, offset: usize) {
        let reset = self.selection != Some(selection) || offset == 0;
        self.selection = Some(selection);
        self.request = Some(request);
        if reset {
            self.rows.clear();
            self.next_offset = None;
            self.previews.clear();
            self.preview_requests.clear();
        }
        self.loading = true;
        self.error = false;
    }

    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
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

    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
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

    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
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

    #[expect(dead_code, reason = "Consumed by the Routines screen view model")]
    fn merge_page(&mut self, offset: usize, page: RoutineListPage) {
        if offset == 0 {
            self.rows.clear();
        }
        let mut seen: HashSet<RoutineId> = self.rows.iter().map(|row| row.id).collect();
        self.rows.extend(
            page.routines
                .into_iter()
                .filter(|item: &RoutineListItem| item.deleted_at.is_none())
                .map(|item| item.definition)
                .filter(|definition| seen.insert(definition.id)),
        );
        self.next_offset = page.next_offset;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectId;

    #[test]
    fn project_switch_discards_a_late_routine_page() {
        let mut state = RoutinesViewState::default();
        let current = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let stale = ProjectSelection::new(ProjectId::new(), CommandId::new());
        let request = CommandId::new();
        state.begin(current, request);
        let outcome = RoutinePageLoadOutcome {
            selection: stale,
            request,
            offset: 0,
            result: Err(ProjectLoadError::Runtime),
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

        let second = routine_item(RoutineId::new(), "Second");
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
        assert_eq!(state.next_offset, None);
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
