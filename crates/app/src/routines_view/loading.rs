use super::*;
use futures_util::stream::{self, StreamExt};

const ROUTINE_PREVIEW_CONCURRENCY: usize = 3;

impl RoutinesView {
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.declared_result = None;
        self.declared_result_task = None;
        self.load_routines(cx);
    }

    pub(crate) fn refresh_after_run_terminal_event(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) {
        if self.selection.project() == project {
            self.load_routines(cx);
        }
    }

    pub(super) fn retry_conflict_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(mut notice) = self.revision_conflict else {
            return;
        };
        notice.stage = RevisionConflictStage::Refreshing;
        self.revision_conflict = Some(notice);
        self.reload(cx);
    }

    pub(super) fn review_conflict_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.conflict_draft.clone() {
            self.editing = Some(draft.editing);
            self.selected_target = draft.selected_target;
            self.weekly = draft.weekly;
            self.frequency_change = draft.frequency_change;
            self.outcome_input.update(cx, |input, cx| {
                input.set_value(draft.title, window, cx);
            });
            self.time_input.update(cx, |input, cx| {
                input.set_value(draft.time, window, cx);
            });
            self.instruction_input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
            self.edit_base_state = if self
                .revision_conflict
                .is_some_and(|notice| !notice.edit_rebased)
            {
                EditBaseState::Stale
            } else {
                EditBaseState::Current
            };
        }
        self.editor_open = true;
        self.focus_title_after_open = true;
        cx.notify();
    }

    pub(super) fn dismiss_conflict_notice(&mut self, cx: &mut Context<Self>) {
        self.revision_conflict = None;
        self.conflict_draft = None;
        cx.notify();
    }

    pub(super) fn conflict_draft_snapshot(&self, cx: &Context<Self>) -> Option<ConflictDraft> {
        self.editing.clone().map(|editing| ConflictDraft {
            editing,
            selected_target: self.selected_target,
            weekly: self.weekly,
            frequency_change: self.frequency_change,
            title: self.outcome_input.read(cx).value().to_string(),
            time: self.time_input.read(cx).value().to_string(),
        })
    }

    pub(super) fn clear_resolved_conflict_draft(&mut self, edited_routine: Option<RoutineId>) {
        if edited_routine.is_some_and(|routine| {
            self.conflict_draft
                .as_ref()
                .is_some_and(|draft| draft.editing.id == routine)
        }) {
            self.conflict_draft = None;
            self.revision_conflict = None;
        }
    }

    pub(super) fn refresh_after_revision_conflict(
        &mut self,
        edited_routine: Option<RoutineId>,
        conflict_draft: Option<ConflictDraft>,
        cx: &mut Context<Self>,
    ) {
        if let Some(conflict_draft) = conflict_draft {
            self.conflict_draft = Some(conflict_draft);
            self.revision_conflict = Some(RevisionConflictNotice {
                stage: RevisionConflictStage::Refreshing,
                edited_routine,
                edit_rebased: false,
            });
            self.edit_base_state = EditBaseState::Stale;
        } else if self.conflict_draft.is_none() {
            self.revision_conflict = Some(RevisionConflictNotice {
                stage: RevisionConflictStage::Refreshing,
                edited_routine,
                edit_rebased: false,
            });
        }
        self.reload(cx);
    }

    pub(super) fn load_routines(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection;
        let request = CommandId::new();
        #[cfg(test)]
        let routine_load_gate = self.routine_load_gate.take();
        self.state.begin(selection, request);
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, 0).await;
            #[cfg(test)]
            if let Some(gate) = routine_load_gate {
                gate.0.store(true, std::sync::atomic::Ordering::Release);
                gate.1.notified().await;
            }
            let _ = this.update(cx, |view, cx| {
                if view.state.apply(outcome) {
                    view.load_task = None;
                    let selection = view.selection;
                    let last_runs = &view.state.last_runs;
                    view.accepted_runs.retain(|routine, accepted| {
                        accepted.selection == selection
                            && !last_runs
                                .get(routine)
                                .copied()
                                .flatten()
                                .is_some_and(|run| {
                                    run.routine == *routine && run.occurrence == accepted.occurrence
                                })
                    });
                    let draft_rebased = view.conflict_draft.as_mut().is_some_and(|draft| {
                        if let Some(current) = view
                            .state
                            .rows
                            .iter()
                            .find(|row| row.id == draft.editing.id)
                            .cloned()
                        {
                            reconcile_unmodified_frequency(
                                draft.frequency_change,
                                &mut draft.weekly,
                                &current.recurrence,
                            );
                            draft.editing = current;
                            true
                        } else {
                            false
                        }
                    });
                    if let Some(notice) = view.revision_conflict
                        && notice.stage == RevisionConflictStage::Refreshing
                    {
                        if view.state.error {
                            view.revision_conflict = Some(RevisionConflictNotice {
                                stage: RevisionConflictStage::RefreshFailed,
                                ..notice
                            });
                        } else {
                            let edit_rebased = notice.edited_routine.is_none() || draft_rebased;
                            view.revision_conflict = Some(RevisionConflictNotice {
                                stage: RevisionConflictStage::Refreshed,
                                edit_rebased,
                                ..notice
                            });
                        }
                    } else if let Some(notice) = view.revision_conflict
                        && notice.edited_routine.is_some()
                    {
                        view.revision_conflict = Some(RevisionConflictNotice {
                            edit_rebased: draft_rebased,
                            ..notice
                        });
                    }
                    view.load_missing_previews(cx);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn load_more_routines(&mut self, cx: &mut Context<Self>) {
        let Some((request, offset)) = self.state.begin_more(self.selection) else {
            return;
        };
        let selection = self.selection;
        let data = self.data.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, offset).await;
            let _ = this.update(cx, |view, cx| {
                let page_loaded = outcome.result.is_ok();
                if view.state.apply_more(outcome) {
                    if page_loaded {
                        view.load_missing_previews(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn load_missing_previews(&mut self, cx: &mut Context<Self>) {
        if self.preview_task.is_some() {
            return;
        }
        let selection = self.selection;
        let data = self.data.clone();
        let routines = self
            .state
            .rows
            .iter()
            .filter(|routine| !self.state.previews.contains_key(&routine.id))
            .map(|routine| routine.id)
            .collect::<Vec<_>>();
        if routines.is_empty() {
            return;
        }

        self.preview_task = Some(cx.spawn(async move |this, cx| {
            let requests = routines
                .into_iter()
                .filter_map(|routine| {
                    let request = CommandId::new();
                    this.update(cx, |view, _| {
                        view.state
                            .begin_preview(selection, routine, request)
                            .then_some((routine, request))
                    })
                    .ok()
                    .flatten()
                })
                .collect::<Vec<_>>();
            let mut outcomes = stream::iter(requests.into_iter().map(|(routine, request)| {
                let data = data.clone();
                async move { data.load_routine_preview(selection, request, routine).await }
            }))
            .buffer_unordered(ROUTINE_PREVIEW_CONCURRENCY);
            while let Some(outcome) = outcomes.next().await {
                let _ = this.update(cx, |view, cx| {
                    if view.state.apply_preview(outcome) {
                        cx.notify();
                    }
                });
            }
            let _ = this.update(cx, |view, cx| {
                view.preview_task = None;
                view.load_missing_previews(cx);
            });
        }));
    }

    pub(super) fn retry_preview(&mut self, routine: RoutineId, cx: &mut Context<Self>) {
        let exists_and_enabled = self
            .state
            .rows
            .iter()
            .any(|row| row.id == routine && row.enabled);
        if !exists_and_enabled || !matches!(self.state.previews.get(&routine), Some(Err(_))) {
            return;
        }

        self.state.previews.remove(&routine);
        self.load_missing_previews(cx);
        cx.notify();
    }

    pub(super) fn toggle_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: Option<hull_runtime::RoutineLastRun>,
        cx: &mut Context<Self>,
    ) {
        let Some(last_run) = last_run else {
            return;
        };
        if last_run.project != self.selection.project() || last_run.routine != routine {
            return;
        }
        let is_open = self.declared_result.as_ref().is_some_and(|detail| {
            detail.selection == self.selection
                && detail.routine == routine
                && detail.last_run == last_run
        });
        if is_open {
            self.declared_result = None;
            self.declared_result_task = None;
            cx.notify();
            return;
        }
        self.load_declared_result(routine, last_run, cx);
    }

    pub(super) fn load_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: hull_runtime::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        let selection = self.selection;
        self.declared_result = Some(DeclaredResultDetail {
            selection,
            routine,
            last_run,
            load: DeclaredResultLoad::Loading,
        });
        let data = self.data.clone();
        self.declared_result_task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_snapshot(last_run.task).await;
            let _ = this.update(cx, |view, cx| {
                let Some(detail) = view.declared_result.as_mut() else {
                    return;
                };
                if detail.selection != selection
                    || detail.routine != routine
                    || detail.last_run != last_run
                {
                    return;
                }
                detail.load = DeclaredResultLoad::Loaded(result.map(Box::new));
                view.declared_result_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn retry_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: hull_runtime::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        if self.declared_result.as_ref().is_some_and(|detail| {
            detail.selection == self.selection
                && detail.routine == routine
                && detail.last_run == last_run
                && matches!(detail.load, DeclaredResultLoad::Loaded(Err(_)))
        }) {
            self.load_declared_result(routine, last_run, cx);
        }
    }
}
