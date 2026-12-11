use super::{
    CompletedResults, CompletedWorkDetail, ContinuationError, OutcomeContentState,
    OutcomeContinuation, TitleContinuation,
};
use crate::runtime_data::ProjectLoadError;
use hull_core::{ProjectCompletedWorkItem, WorkOutcomeKind};
use std::rc::Rc;

#[derive(Clone, Copy)]
struct ContinuationBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
}

fn current_detail(
    details: &mut std::collections::HashMap<hull_core::TaskId, CompletedWorkDetail>,
    current_generation: usize,
    generation: usize,
    task: hull_core::TaskId,
) -> Option<&mut CompletedWorkDetail> {
    (current_generation == generation)
        .then(|| details.get_mut(&task))
        .flatten()
}

impl CompletedResults {
    pub(in crate::shell) fn load_full_title(
        &mut self,
        item: &ProjectCompletedWorkItem,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.task.is_some() || self.accepting.is_some() || !item.title_truncated {
            return;
        }
        let selection = self.selection;
        let generation = self.details_generation;
        let task = item.task;
        let revision = item.task_revision;
        let expected_outcome_revision = item.outcome_revision;
        let state = self
            .details
            .entry(task)
            .or_default()
            .title
            .get_or_insert_with(TitleContinuation::default);
        if state.loading || state.loaded {
            return;
        }
        state.loading = true;
        state.error = None;
        let data = self.data.clone();
        state.task = Some(cx.spawn(async move |this, cx| {
            let result = data.project_task_title(task).await;
            this.update(cx, |view, cx| {
                if !view.has_current_item(selection, task, revision, expected_outcome_revision) {
                    return;
                }
                let Some(state) =
                    current_detail(&mut view.details, view.details_generation, generation, task)
                        .and_then(|detail| detail.title.as_mut())
                else {
                    return;
                };
                state.loading = false;
                match result {
                    Ok(text) => {
                        state.text = text;
                        state.loaded = true;
                    }
                    Err(_) => state.error = Some(Rc::new(ContinuationError::Request)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(in crate::shell) fn load_full_outcome(
        &mut self,
        item: &ProjectCompletedWorkItem,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(revision) = item.outcome_revision else {
            return;
        };
        if self.task.is_some() || self.accepting.is_some() {
            return;
        }
        let (selection, generation, task, task_revision) = (
            self.selection,
            self.details_generation,
            item.task,
            item.task_revision,
        );
        let binding = ContinuationBinding {
            project: selection.project(),
            task,
            revision,
        };
        let detail = self.details.entry(task).or_default();
        let state = detail
            .outcome
            .get_or_insert_with(OutcomeContinuation::default);
        if state.loading
            || state.error.as_deref() == Some(&ContinuationError::Changed)
            || (state.content != OutcomeContentState::NotLoaded && state.next.is_none())
        {
            return;
        }
        let text_offset = state.text.len() as u64;
        let evidence_offset = state.evidence.len() as u64;
        let cursor = state.next.clone();
        state.loading = true;
        state.error = None;
        let data = self.data.clone();
        state.task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_outcome_page(task, cursor).await;
            this.update(cx, |view, cx| {
                if !view.has_current_item(selection, task, task_revision, Some(revision)) {
                    return;
                }
                let Some(state) =
                    current_detail(&mut view.details, view.details_generation, generation, task)
                        .and_then(|detail| detail.outcome.as_mut())
                else {
                    return;
                };
                state.loading = false;
                match result {
                    Ok(Some(page)) => {
                        apply_outcome_page(state, page, binding, text_offset, evidence_offset)
                    }
                    Ok(None) if state.content == OutcomeContentState::NotLoaded => {
                        state.content = OutcomeContentState::Missing;
                        state.next = None;
                    }
                    Ok(None) => clear_outcome_state(state, ContinuationError::Changed),
                    Err(error) => apply_outcome_error(state, &error),
                }
                let more = state.next.is_some() && state.error.is_none();
                cx.notify();
                if more
                    && let super::CompletedResultsPage::Ready(page) = &view.items
                    && let Some(item) = page.items.iter().find(|item| item.task == task).cloned()
                {
                    view.load_full_outcome(&item, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(in crate::shell) fn can_continue_item(
        &self,
        selection: super::super::ProjectSelection,
        item: &ProjectCompletedWorkItem,
    ) -> bool {
        self.task.is_none()
            && self.accepting.is_none()
            && self.has_current_item(
                selection,
                item.task,
                item.task_revision,
                item.outcome_revision,
            )
    }

    pub(in crate::shell) fn has_current_item(
        &self,
        selection: super::super::ProjectSelection,
        task: hull_core::TaskId,
        task_revision: u64,
        outcome_revision: Option<u64>,
    ) -> bool {
        self.selection == selection
            && matches!(&self.items, super::CompletedResultsPage::Ready(items)
                if items.items.iter().any(|item| item.task == task
                    && item.task_revision == task_revision
                    && item.outcome_revision == outcome_revision))
    }
}

fn apply_outcome_page(
    state: &mut OutcomeContinuation,
    page: hull_core::WorkOutcomePage,
    binding: ContinuationBinding,
    expected_text_offset: u64,
    expected_evidence_offset: u64,
) {
    if !outcome_page_is_consistent(
        state,
        &page,
        binding,
        expected_text_offset,
        expected_evidence_offset,
    ) {
        clear_outcome_state(state, ContinuationError::Changed);
        return;
    }
    state.text.push_str(&page.text);
    state.evidence.extend(page.evidence);
    state.total_text_bytes = Some(page.total_text_bytes);
    state.total_evidence = Some(page.total_evidence);
    state.next = page.next_cursor;
    state.content = OutcomeContentState::Loaded;
    state.error = None;
}

fn outcome_page_is_consistent(
    state: &OutcomeContinuation,
    page: &hull_core::WorkOutcomePage,
    binding: ContinuationBinding,
    expected_text_offset: u64,
    expected_evidence_offset: u64,
) -> bool {
    let text_end = page.text_offset.saturating_add(page.text.len() as u64);
    let evidence_end = page
        .evidence_offset
        .saturating_add(page.evidence.len() as u64);
    page.project == binding.project
        && page.task == binding.task
        && page.source_task == binding.task
        && page.kind == WorkOutcomeKind::Completion
        && page.outcome_revision == binding.revision
        // Reject a duplicate response after the accumulated result has advanced.
        && state.text.len() as u64 == expected_text_offset
        && state.evidence.len() as u64 == expected_evidence_offset
        && page.text_offset == expected_text_offset
        && page.evidence_offset == expected_evidence_offset
        && state
            .total_text_bytes
            .is_none_or(|total| total == page.total_text_bytes)
        && state
            .total_evidence
            .is_none_or(|total| total == page.total_evidence)
        && page.text_has_more == (text_end < page.total_text_bytes)
        && page.evidence_has_more == (evidence_end < page.total_evidence)
        && (page.text_has_more || page.evidence_has_more) == page.next_cursor.is_some()
        && page.next_cursor.as_ref().is_none_or(|cursor| {
            cursor.project == binding.project
                && cursor.task == binding.task
                && cursor.kind == WorkOutcomeKind::Completion
                && cursor.outcome_revision == binding.revision
                && cursor.text_offset == text_end
                && cursor.evidence_offset == evidence_end
        })
        && page
            .next_cursor
            .as_ref()
            .is_none_or(|next| state.next.as_ref() != Some(next))
}

fn apply_outcome_error(state: &mut OutcomeContinuation, error: &ProjectLoadError) {
    if error.is_revision_conflict() {
        clear_outcome_state(state, ContinuationError::Changed);
    } else {
        state.error = Some(Rc::new(ContinuationError::Request));
    }
}

fn clear_outcome_state(state: &mut OutcomeContinuation, error: ContinuationError) {
    state.text.clear();
    state.evidence.clear();
    state.total_text_bytes = None;
    state.total_evidence = None;
    state.next = None;
    state.content = OutcomeContentState::NotLoaded;
    state.error = Some(Rc::new(error));
}

#[cfg(test)]
mod tests;
