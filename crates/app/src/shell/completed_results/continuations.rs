use super::{CompletedResults, ContinuationError, OutcomeContentState, OutcomeContinuation};
use crate::runtime_data::ProjectLoadError;
use hull_core::WorkOutcomeKind;

#[derive(Clone, Copy)]
struct ContinuationBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
}

impl CompletedResults {
    /// Reads the open result's report page by page until it is all there or a read fails.
    pub(in crate::shell) fn load_report(&mut self, cx: &mut gpui::Context<Self>) {
        let project = self.selection.project();
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let (task, task_revision) = (open.item.task, open.item.task_revision);
        let Some(revision) = open.item.outcome_revision else {
            open.report.content = OutcomeContentState::Missing;
            return;
        };
        let binding = ContinuationBinding {
            project,
            task,
            revision,
        };
        let state = &mut open.report;
        if state.loading
            || state.error == Some(ContinuationError::Changed)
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
                let Some(open) = view.open.as_mut().filter(|open| {
                    open.item.task == task
                        && open.item.task_revision == task_revision
                        && open.item.outcome_revision == Some(revision)
                }) else {
                    return;
                };
                let state = &mut open.report;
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
                if more {
                    view.load_report(cx);
                }
            })
            .ok();
        }));
        cx.notify();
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
        state.error = Some(ContinuationError::Request);
    }
}

fn clear_outcome_state(state: &mut OutcomeContinuation, error: ContinuationError) {
    state.text.clear();
    state.evidence.clear();
    state.total_text_bytes = None;
    state.total_evidence = None;
    state.next = None;
    state.content = OutcomeContentState::NotLoaded;
    state.error = Some(error);
}

#[cfg(test)]
mod tests;
