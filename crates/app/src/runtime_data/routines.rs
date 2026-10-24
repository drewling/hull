//! Bounded Runtime adapters and presentation state for the project Routines view.

use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, RoutineDefinition, RoutineId};
use hull_runtime::RoutineNextRunPreview;
use hull_store::{RoutineListItem, RoutineListPage};
use std::collections::{HashMap, HashSet};

pub(crate) const ROUTINE_PAGE_SIZE: usize = 50;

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

impl RuntimeProjectData {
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

/// Screen state keeps pagination global to the selected project and distinguishes load failures
/// from an empty result. Late pages are ignored unless both project selection and request match.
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
    pub fn begin(&mut self, selection: ProjectSelection, request: CommandId) {
        self.selection = Some(selection);
        self.request = Some(request);
        self.rows.clear();
        self.next_offset = None;
        self.previews.clear();
        self.preview_requests.clear();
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
}
