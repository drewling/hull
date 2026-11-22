use super::{
    CompletedResults, ContinuationError, OutcomeContentState, OutcomeContinuation,
    TitleContinuation,
};
use crate::runtime_data::ProjectLoadError;
use hull_core::{ProjectCompletedWorkItem, WorkOutcomeKind};

#[derive(Clone, Copy)]
struct ContinuationBinding {
    project: hull_core::ProjectId,
    task: hull_core::TaskId,
    revision: u64,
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
        let task = item.task;
        let revision = item.task_revision;
        let expected_outcome_revision = item.outcome_revision;
        let binding = ContinuationBinding {
            project: selection.project(),
            task,
            revision,
        };
        let state = self
            .details
            .entry(task)
            .or_default()
            .title
            .get_or_insert_with(TitleContinuation::default);
        if state.loading
            || state.error == Some(ContinuationError::Changed)
            || (state.loaded && state.next.is_none())
        {
            return;
        }
        let offset = state.text.len() as u64;
        let cursor = state.next.clone();
        state.loading = true;
        state.error = None;
        let data = self.data.clone();
        state.task = Some(cx.spawn(async move |this, cx| {
            let result = data.project_task_title_page(task, cursor).await;
            this.update(cx, |view, cx| {
                if !view.has_current_item(selection, task, revision, expected_outcome_revision) {
                    return;
                }
                let Some(state) = view
                    .details
                    .get_mut(&task)
                    .and_then(|detail| detail.title.as_mut())
                else {
                    return;
                };
                state.loading = false;
                match result {
                    Ok(page) => apply_title_page(state, page, binding, offset),
                    Err(error) => apply_title_error(state, &error),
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
        let (selection, task, task_revision) = (self.selection, item.task, item.task_revision);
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
                if !view.has_current_item(selection, task, task_revision, Some(revision)) {
                    return;
                }
                let Some(state) = view
                    .details
                    .get_mut(&task)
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
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(in crate::shell) fn has_current_item(
        &self,
        selection: super::super::ProjectSelection,
        task: hull_core::TaskId,
        task_revision: u64,
        outcome_revision: Option<u64>,
    ) -> bool {
        self.selection == selection
            && matches!(&self.items, super::super::ProjectHomeSection::Ready(items)
                if items.iter().any(|item| item.task == task
                    && item.task_revision == task_revision
                    && item.outcome_revision == outcome_revision))
    }
}

fn apply_title_page(
    state: &mut TitleContinuation,
    page: hull_core::ProjectTaskTitlePage,
    binding: ContinuationBinding,
    expected_offset: u64,
) {
    if !title_page_is_consistent(state, &page, binding, expected_offset) {
        clear_title_state(state, ContinuationError::Changed);
        return;
    }
    state.text.push_str(&page.title);
    state.total_bytes = Some(page.total_title_bytes);
    state.next = page.next_cursor;
    state.loaded = true;
    state.error = None;
}

fn title_page_is_consistent(
    state: &TitleContinuation,
    page: &hull_core::ProjectTaskTitlePage,
    binding: ContinuationBinding,
    expected_offset: u64,
) -> bool {
    let end = page.byte_offset.saturating_add(page.title.len() as u64);
    page.project == binding.project
        && page.task == binding.task
        && page.task_revision == binding.revision
        && page.byte_offset == expected_offset
        && state
            .total_bytes
            .is_none_or(|total| total == page.total_title_bytes)
        && page.has_more == (end < page.total_title_bytes)
        && page.has_more == page.next_cursor.is_some()
        && page.next_cursor.as_ref().is_none_or(|cursor| {
            cursor.project == binding.project
                && cursor.task == binding.task
                && cursor.task_revision == binding.revision
                && cursor.byte_offset == end
        })
        && page
            .next_cursor
            .as_ref()
            .is_none_or(|next| state.next.as_ref() != Some(next))
}

fn apply_title_error(state: &mut TitleContinuation, error: &ProjectLoadError) {
    if error.is_revision_conflict() {
        clear_title_state(state, ContinuationError::Changed);
    } else {
        state.error = Some(ContinuationError::Request);
    }
}

fn clear_title_state(state: &mut TitleContinuation, error: ContinuationError) {
    state.text.clear();
    state.total_bytes = None;
    state.next = None;
    state.loaded = false;
    state.error = Some(error);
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
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct TitleBinding {
        project: hull_core::ProjectId,
        task: hull_core::TaskId,
        revision: u64,
        total: u64,
    }

    #[derive(Clone, Copy)]
    struct OutcomeBinding {
        project: hull_core::ProjectId,
        task: hull_core::TaskId,
        revision: u64,
        total: u64,
    }

    fn title_page(
        binding: TitleBinding,
        offset: u64,
        title: &str,
        next: Option<hull_core::ProjectTaskTitleCursor>,
    ) -> hull_core::ProjectTaskTitlePage {
        hull_core::ProjectTaskTitlePage {
            project: binding.project,
            task: binding.task,
            task_revision: binding.revision,
            byte_offset: offset,
            title: title.to_owned(),
            total_title_bytes: binding.total,
            has_more: next.is_some(),
            next_cursor: next,
        }
    }

    fn outcome_page(
        binding: OutcomeBinding,
        offset: u64,
        text: &str,
        next: Option<hull_core::WorkOutcomeCursor>,
    ) -> hull_core::WorkOutcomePage {
        hull_core::WorkOutcomePage {
            project: binding.project,
            task: binding.task,
            source_task: binding.task,
            kind: WorkOutcomeKind::Completion,
            outcome_revision: binding.revision,
            text: text.to_owned(),
            text_offset: offset,
            total_text_bytes: binding.total,
            text_has_more: next.is_some(),
            evidence: Vec::new(),
            evidence_offset: 0,
            total_evidence: 0,
            evidence_has_more: false,
            next_cursor: next,
        }
    }

    fn partial_title(project: hull_core::ProjectId, task: hull_core::TaskId) -> TitleContinuation {
        TitleContinuation {
            text: "partial title".to_owned(),
            total_bytes: Some(40),
            next: Some(hull_core::ProjectTaskTitleCursor {
                project,
                task,
                task_revision: 4,
                byte_offset: 13,
            }),
            loaded: true,
            ..TitleContinuation::default()
        }
    }

    fn partial_outcome(
        project: hull_core::ProjectId,
        task: hull_core::TaskId,
        evidence: hull_core::ArtifactRef,
    ) -> OutcomeContinuation {
        OutcomeContinuation {
            text: "partial outcome".to_owned(),
            total_text_bytes: Some(40),
            evidence: vec![evidence],
            total_evidence: Some(1),
            next: Some(hull_core::WorkOutcomeCursor {
                project,
                task,
                kind: WorkOutcomeKind::Completion,
                outcome_revision: 7,
                text_offset: 15,
                evidence_offset: 1,
            }),
            content: OutcomeContentState::Loaded,
            ..OutcomeContinuation::default()
        }
    }

    #[test]
    fn title_pages_append_exact_text_and_reject_revision_changes() {
        let project = hull_core::ProjectId::new();
        let task = hull_core::TaskId::new();
        let binding = TitleBinding {
            project,
            task,
            revision: 4,
            total: 12,
        };
        let next = hull_core::ProjectTaskTitleCursor {
            project,
            task,
            task_revision: 4,
            byte_offset: 6,
        };
        let mut state = TitleContinuation::default();
        apply_title_page(
            &mut state,
            title_page(binding, 0, "first ", Some(next.clone())),
            ContinuationBinding {
                project,
                task,
                revision: 4,
            },
            0,
        );
        apply_title_page(
            &mut state,
            title_page(binding, 6, "second", None),
            ContinuationBinding {
                project,
                task,
                revision: 4,
            },
            6,
        );
        assert_eq!(state.text, "first second");
        assert!(state.loaded);

        let changed = TitleBinding {
            revision: 5,
            ..binding
        };
        apply_title_page(
            &mut state,
            title_page(changed, 0, "replacement", None),
            ContinuationBinding {
                project,
                task,
                revision: 4,
            },
            0,
        );
        assert!(state.text.is_empty());
        assert_eq!(state.error, Some(ContinuationError::Changed));
    }

    #[test]
    fn outcome_pages_append_exact_text_and_reject_wrong_sources() {
        let project = hull_core::ProjectId::new();
        let task = hull_core::TaskId::new();
        let binding = OutcomeBinding {
            project,
            task,
            revision: 7,
            total: 6,
        };
        let next = hull_core::WorkOutcomeCursor {
            project,
            task,
            kind: WorkOutcomeKind::Completion,
            outcome_revision: 7,
            text_offset: 3,
            evidence_offset: 0,
        };
        let mut state = OutcomeContinuation::default();
        apply_outcome_page(
            &mut state,
            outcome_page(binding, 0, "abc", Some(next.clone())),
            ContinuationBinding {
                project,
                task,
                revision: 7,
            },
            0,
            0,
        );
        apply_outcome_page(
            &mut state,
            outcome_page(binding, 3, "def", None),
            ContinuationBinding {
                project,
                task,
                revision: 7,
            },
            3,
            0,
        );
        assert_eq!(state.text, "abcdef");
        assert_eq!(state.content, OutcomeContentState::Loaded);

        let mut wrong_source = outcome_page(binding, 0, "wrong!", None);
        wrong_source.source_task = hull_core::TaskId::new();
        apply_outcome_page(
            &mut state,
            wrong_source,
            ContinuationBinding {
                project,
                task,
                revision: 7,
            },
            0,
            0,
        );
        assert!(state.text.is_empty());
        assert_eq!(state.error, Some(ContinuationError::Changed));
    }

    #[test]
    fn terminal_first_pages_are_accepted_for_short_titles_and_outcomes() {
        let project = hull_core::ProjectId::new();
        let task = hull_core::TaskId::new();
        let mut title = TitleContinuation::default();
        apply_title_page(
            &mut title,
            title_page(
                TitleBinding {
                    project,
                    task,
                    revision: 4,
                    total: 5,
                },
                0,
                "title",
                None,
            ),
            ContinuationBinding {
                project,
                task,
                revision: 4,
            },
            0,
        );
        assert_eq!(title.text, "title");
        assert!(title.loaded);
        assert!(title.next.is_none());
        assert_eq!(title.error, None);

        let mut outcome = OutcomeContinuation::default();
        apply_outcome_page(
            &mut outcome,
            outcome_page(
                OutcomeBinding {
                    project,
                    task,
                    revision: 7,
                    total: 7,
                },
                0,
                "result!",
                None,
            ),
            ContinuationBinding {
                project,
                task,
                revision: 7,
            },
            0,
            0,
        );
        assert_eq!(outcome.text, "result!");
        assert_eq!(outcome.content, OutcomeContentState::Loaded);
        assert!(outcome.next.is_none());
        assert_eq!(outcome.error, None);
    }

    #[test]
    fn revision_conflicts_discard_partial_pages_but_other_errors_preserve_them() {
        let (title_conflict, outcome_conflict) =
            crate::runtime_data::test_support::stale_continuation_conflicts();
        assert!(title_conflict.is_revision_conflict());
        assert!(outcome_conflict.is_revision_conflict());
        let (project, task) = (hull_core::ProjectId::new(), hull_core::TaskId::new());
        let mut title = partial_title(project, task);
        apply_title_error(&mut title, &title_conflict);
        assert_eq!(title.error, Some(ContinuationError::Changed));
        assert!(title.text.is_empty() && title.next.is_none() && !title.loaded);
        let mut title = partial_title(project, task);
        apply_title_error(&mut title, &crate::runtime_data::ProjectLoadError::Busy);
        assert_eq!(title.error, Some(ContinuationError::Request));
        assert_eq!(title.text, "partial title");
        assert!(title.next.is_some() && title.loaded);

        let evidence = hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new(format!("{project}/partial.txt")).unwrap(),
            content_hash: hull_core::ContentHash::sha256(b"partial"),
            media_type: Some("text/plain".into()),
            integrity_commitment: None,
        };
        let mut outcome = partial_outcome(project, task, evidence.clone());
        apply_outcome_error(&mut outcome, &outcome_conflict);
        assert_eq!(outcome.error, Some(ContinuationError::Changed));
        assert!(outcome.text.is_empty() && outcome.evidence.is_empty());
        assert!(outcome.next.is_none());
        assert_eq!(outcome.content, OutcomeContentState::NotLoaded);
        let mut outcome = partial_outcome(project, task, evidence.clone());
        apply_outcome_error(&mut outcome, &crate::runtime_data::ProjectLoadError::Busy);
        assert_eq!(outcome.error, Some(ContinuationError::Request));
        assert_eq!(outcome.text, "partial outcome");
        assert_eq!(outcome.evidence, vec![evidence]);
        assert!(outcome.next.is_some());
        assert_eq!(outcome.content, OutcomeContentState::Loaded);
    }
}
