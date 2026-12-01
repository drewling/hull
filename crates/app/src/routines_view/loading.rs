use super::*;
use crate::runtime_data::ProjectLoadError;

#[cfg(test)]
mod tests;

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

    pub(super) fn retry_conflict_refresh(
        &mut self,
        selection: ProjectSelection,
        mut notice: RevisionConflictNotice,
        request: Option<CommandId>,
        cx: &mut Context<Self>,
    ) {
        if self.selection != selection
            || self.revision_conflict != Some(notice)
            || notice.stage != RevisionConflictStage::RefreshFailed
            || self.state.loading
            || self.state.request() != request
        {
            return;
        }
        notice.stage = RevisionConflictStage::Refreshing;
        self.revision_conflict = Some(notice);
        self.reload(cx);
    }

    pub(super) fn review_conflict_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.conflict_draft.clone() {
            self.editing = Some(draft.editing);
            self.instruction_editable = draft.instruction_editable;
            self.instruction_loaded = true;
            self.instruction_failure = None;
            self.selected_target = draft.selected_target;
            self.frequency = draft.frequency;
            self.frequency_change = draft.frequency_change;
            self.outcome_input.update(cx, |input, cx| {
                input.set_value(draft.title, window, cx);
            });
            self.time_input.update(cx, |input, cx| {
                input.set_value(draft.time, window, cx);
            });
            self.date_picker.update(cx, |picker, cx| {
                picker.set_date(draft.date, window, cx);
            });
            self.instruction_input.update(cx, |input, cx| {
                input.set_value(draft.instruction, window, cx)
            });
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
        self.open_editor_dialog(window, cx);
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
            frequency: self.frequency,
            frequency_change: self.frequency_change,
            title: self.outcome_input.read(cx).value().to_string(),
            time: self.time_input.read(cx).value().to_string(),
            date: self.date_picker.read(cx).date(),
            instruction: self.instruction_input.read(cx).value().to_string(),
            instruction_editable: self.instruction_editable,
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
                gate.0.notify_one();
                gate.1.notified().await;
            }
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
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
                            reconcile_unmodified_schedule(draft, &current.recurrence);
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
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn load_more_routines(&mut self, cx: &mut Context<Self>) {
        let Some((request, offset)) = self.state.begin_more(self.selection) else {
            return;
        };
        let selection = self.selection;
        let data = self.data.clone();
        #[cfg(test)]
        let routine_load_gate = self.routine_load_gate.take();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, offset).await;
            #[cfg(test)]
            if let Some(gate) = &routine_load_gate {
                gate.0.notify_one();
                gate.1.notified().await;
            }
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
                if view.state.apply_more(outcome) {
                    cx.notify();
                }
            })
            .ok();
            #[cfg(test)]
            if let Some(gate) = routine_load_gate {
                gate.0.notify_one();
            }
        })
        .detach();
    }

    pub(super) fn toggle_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: Option<hull_core::RoutineLastRun>,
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
        last_run: hull_core::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        let selection = self.selection;
        self.declared_result = Some(DeclaredResultDetail {
            selection,
            routine,
            last_run,
            load: DeclaredResultLoad::Loading,
        });
        self.declared_result_task = None;
        let data = self.data.clone();
        self.declared_result_task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_outcome_page(last_run.task, None).await;
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
                let Some(detail) = view.declared_result.as_mut() else {
                    return;
                };
                if detail.selection != selection
                    || detail.routine != routine
                    || detail.last_run != last_run
                {
                    return;
                }
                detail.load = DeclaredResultLoad::Loaded(
                    result
                        .map(|page| {
                            initial_declared_result_pages(selection, routine, last_run, page)
                        })
                        .map_err(|_| Rc::new(DeclaredResultPageError::Request)),
                );
                view.declared_result_task = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn load_more_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: hull_core::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        if self.declared_result_task.is_some() {
            return;
        }
        let Some(request) = self.take_declared_result_page_request(routine, last_run) else {
            return;
        };
        let data = self.data.clone();
        self.declared_result_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .work_outcome_page(request.last_run.task, Some(request.cursor.clone()))
                .await;
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
                let Some(detail) = view.declared_result.as_mut() else {
                    return;
                };
                if !declared_result_request_matches(detail, &request) {
                    return;
                }
                apply_declared_result_page_response(detail, &request, result);
                view.declared_result_task = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn take_declared_result_page_request(
        &mut self,
        routine: RoutineId,
        last_run: hull_core::RoutineLastRun,
    ) -> Option<DeclaredResultPageRequest> {
        let selection = self.selection;
        let detail = self.declared_result.as_mut()?;
        if detail.selection != selection || detail.routine != routine || detail.last_run != last_run
        {
            return None;
        }
        let DeclaredResultLoad::Loaded(Ok(pages)) = &mut detail.load else {
            return None;
        };
        let cursor = pages.next_cursor.clone()?;
        let outcome_revision = pages.outcome_revision?;
        let text_offset = match &pages.value {
            DeclaredResultValue::Text(text) => text.len() as u64,
            _ => return None,
        };
        if cursor.project != selection.project()
            || cursor.task != last_run.task
            || cursor.kind != hull_core::WorkOutcomeKind::Completion
            || cursor.outcome_revision != outcome_revision
            || cursor.text_offset != text_offset
            || cursor.evidence_offset != pages.evidence.len() as u64
        {
            clear_stale_declared_result(pages);
            return None;
        }
        pages.loading_more = true;
        pages.error = None;
        Some(DeclaredResultPageRequest {
            selection,
            routine,
            last_run,
            cursor,
        })
    }

    pub(super) fn activate_declared_result_action(
        &mut self,
        routine: RoutineId,
        last_run: hull_core::RoutineLastRun,
        (rendered, failure): (&DeclaredResultAction, Option<&Rc<DeclaredResultPageError>>),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.declared_result_task.is_some()
            || self.state.last_runs.get(&routine).copied().flatten() != Some(last_run)
        {
            return false;
        }
        let action = self.declared_result.as_ref().and_then(|detail| {
            if detail.selection != self.selection
                || detail.routine != routine
                || detail.last_run != last_run
            {
                return None;
            }
            match &detail.load {
                DeclaredResultLoad::Loaded(Err(error)) => {
                    Some((DeclaredResultAction::RetryFirstPage, Some(error)))
                }
                DeclaredResultLoad::Loaded(Ok(pages)) => {
                    pages.action().map(|action| (action, pages.error.as_ref()))
                }
                DeclaredResultLoad::Loading => None,
            }
        });
        if !action.is_some_and(|(current, error)| {
            &current == rendered && error.map(Rc::as_ptr) == failure.map(Rc::as_ptr)
        }) {
            return false;
        }
        match rendered {
            DeclaredResultAction::LoadNext(_) | DeclaredResultAction::RetryNext(_) => {
                self.load_more_declared_result(routine, last_run, cx);
            }
            DeclaredResultAction::RetryFirstPage | DeclaredResultAction::Reload => {
                self.load_declared_result(routine, last_run, cx);
            }
        }
        true
    }
}

struct DeclaredResultPageRequest {
    selection: ProjectSelection,
    routine: RoutineId,
    last_run: hull_core::RoutineLastRun,
    cursor: hull_core::WorkOutcomeCursor,
}

fn declared_result_request_matches(
    detail: &DeclaredResultDetail,
    request: &DeclaredResultPageRequest,
) -> bool {
    detail.selection == request.selection
        && detail.routine == request.routine
        && detail.last_run == request.last_run
}

fn apply_declared_result_page_response(
    detail: &mut DeclaredResultDetail,
    request: &DeclaredResultPageRequest,
    result: Result<Option<hull_core::WorkOutcomePage>, ProjectLoadError>,
) {
    let DeclaredResultLoad::Loaded(Ok(pages)) = &mut detail.load else {
        return;
    };
    pages.loading_more = false;
    match result {
        Ok(Some(page)) => {
            append_declared_result_page(pages, request, page);
        }
        Ok(None) => clear_stale_declared_result(pages),
        Err(error) if error.is_revision_conflict() => clear_stale_declared_result(pages),
        Err(_) => pages.error = Some(Rc::new(DeclaredResultPageError::Request)),
    }
}

fn initial_declared_result_pages(
    selection: ProjectSelection,
    routine: RoutineId,
    last_run: hull_core::RoutineLastRun,
    page: Option<hull_core::WorkOutcomePage>,
) -> DeclaredResultPages {
    let value = super::declared_result_value(selection.project(), routine, last_run, page.as_ref());
    let mut pages = DeclaredResultPages {
        value,
        outcome_revision: None,
        total_text_bytes: 0,
        next_cursor: None,
        evidence: Vec::new(),
        total_evidence: 0,
        loading_more: false,
        error: None,
    };
    if let Some(page) = page {
        let cursor_matches = page.next_cursor.as_ref().is_none_or(|cursor| {
            cursor.project == selection.project()
                && cursor.task == last_run.task
                && cursor.kind == hull_core::WorkOutcomeKind::Completion
                && cursor.outcome_revision == page.outcome_revision
                && cursor.text_offset == page.text.len() as u64
                && cursor.evidence_offset == page.evidence.len() as u64
        });
        let valid_first_page = page.text_offset == 0
            && page.evidence_offset == 0
            && page.text_has_more == ((page.text.len() as u64) < page.total_text_bytes)
            && page.evidence_has_more == ((page.evidence.len() as u64) < page.total_evidence)
            && page.next_cursor.is_some() == (page.text_has_more || page.evidence_has_more)
            && cursor_matches;
        if !valid_first_page {
            pages.value = DeclaredResultValue::BindingMismatch;
            return pages;
        }
        if !matches!(&pages.value, DeclaredResultValue::Text(_)) {
            return pages;
        }
        pages.outcome_revision = Some(page.outcome_revision);
        pages.total_text_bytes = page.total_text_bytes;
        pages.total_evidence = page.total_evidence;
        pages.evidence = page.evidence;
        pages.next_cursor = page.next_cursor;
    }
    pages
}

fn append_declared_result_page(
    pages: &mut DeclaredResultPages,
    request: &DeclaredResultPageRequest,
    page: hull_core::WorkOutcomePage,
) {
    let text_end = page.text_offset.saturating_add(page.text.len() as u64);
    let evidence_end = page
        .evidence_offset
        .saturating_add(page.evidence.len() as u64);
    let cursor = &request.cursor;
    let cursor_matches = page.next_cursor.as_ref().is_none_or(|next| {
        next.project == cursor.project
            && next.task == cursor.task
            && next.kind == cursor.kind
            && next.outcome_revision == cursor.outcome_revision
            && next.text_offset == text_end
            && next.evidence_offset == evidence_end
    });
    let valid = page.project == cursor.project
        && page.task == cursor.task
        && page.source_task == cursor.task
        && page.kind == cursor.kind
        && page.outcome_revision == cursor.outcome_revision
        && page.text_offset == cursor.text_offset
        && page.evidence_offset == cursor.evidence_offset
        && page.total_text_bytes == pages.total_text_bytes
        && page.total_evidence == pages.total_evidence
        && page.text_has_more == (text_end < page.total_text_bytes)
        && page.evidence_has_more == (evidence_end < page.total_evidence)
        && page.next_cursor.is_some() == (page.text_has_more || page.evidence_has_more)
        && cursor_matches
        && page.next_cursor.as_ref() != Some(&request.cursor);
    if !valid {
        clear_stale_declared_result(pages);
        return;
    }
    let DeclaredResultValue::Text(text) = &mut pages.value else {
        clear_stale_declared_result(pages);
        return;
    };
    text.push_str(&page.text);
    pages.evidence.extend(page.evidence);
    pages.next_cursor = page.next_cursor;
}

fn clear_stale_declared_result(pages: &mut DeclaredResultPages) {
    pages.value = DeclaredResultValue::Text(String::new());
    pages.outcome_revision = None;
    pages.total_text_bytes = 0;
    pages.next_cursor = None;
    pages.evidence.clear();
    pages.total_evidence = 0;
    pages.loading_more = false;
    pages.error = Some(Rc::new(DeclaredResultPageError::Changed));
}
