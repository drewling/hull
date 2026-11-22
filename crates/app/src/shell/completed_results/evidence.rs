use super::{
    CompletedResults, ContinuationError, EvidenceArtifactContinuation, OutcomeContentState,
    OutcomeContinuation,
};
use crate::runtime_data::ProjectLoadError;
use crate::theme::ActiveHullTheme as _;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable};
use gpui_kit::TestSupportExt;
use hull_core::{
    ProjectCompletedWorkItem, WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES, WorkEvidenceArtifactPage,
    WorkEvidenceArtifactSelection, WorkEvidenceArtifactUnavailableReason,
};

#[derive(Clone, Copy)]
struct EvidenceRequestBinding {
    project_selection: super::super::ProjectSelection,
    task: hull_core::TaskId,
    task_revision: u64,
    selection: WorkEvidenceArtifactSelection,
    expected_offset: u64,
}

impl CompletedResults {
    pub(in crate::shell) fn load_evidence_artifact_page(
        &mut self,
        item: &ProjectCompletedWorkItem,
        evidence_index: u64,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(outcome_revision) = item.outcome_revision else {
            return;
        };
        if self.task.is_some() || self.accepting.is_some() {
            return;
        }
        let selection = WorkEvidenceArtifactSelection {
            project: self.selection.project(),
            task: item.task,
            outcome_revision,
            evidence_index,
        };
        let Some(cursor) = self.prepare_evidence_request(selection) else {
            cx.notify();
            return;
        };
        let utf8_carry = self
            .evidence_artifact
            .as_ref()
            .and_then(|state| {
                let bytes = state.bytes.as_deref()?;
                Some(decode_evidence_text(&state.utf8_carry, bytes, state.next.is_some()).carry_out)
            })
            .unwrap_or_default();
        self.request_evidence_page(item, selection, cursor, utf8_carry, cx);
    }

    fn prepare_evidence_request(
        &mut self,
        selection: WorkEvidenceArtifactSelection,
    ) -> Option<Option<hull_core::WorkEvidenceArtifactCursor>> {
        let outcome = self
            .details
            .get(&selection.task)
            .and_then(|detail| detail.outcome.as_ref())
            .filter(|outcome| outcome.content == OutcomeContentState::Loaded)?;
        let Ok(evidence_count) = u64::try_from(outcome.evidence.len()) else {
            return None;
        };
        if selection.evidence_index >= evidence_count || outcome.loading {
            return None;
        }
        if !self
            .evidence_artifact
            .as_ref()
            .is_some_and(|state| state.selection == Some(selection))
        {
            self.evidence_artifact = Some(EvidenceArtifactContinuation {
                selection: Some(selection),
                ..EvidenceArtifactContinuation::default()
            });
        }
        let state = self.evidence_artifact.as_mut()?;
        if state.loading
            || state.error == Some(ContinuationError::Changed)
            || state.unavailable.is_some()
            || (state.bytes.is_some() && state.next.is_none() && state.error.is_none())
        {
            return None;
        }
        let cursor = state.next.clone();
        if cursor
            .as_ref()
            .is_some_and(|cursor| cursor.selection != selection)
        {
            clear_evidence_state(state, ContinuationError::Changed);
            return None;
        }
        Some(cursor)
    }

    fn request_evidence_page(
        &mut self,
        item: &ProjectCompletedWorkItem,
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<hull_core::WorkEvidenceArtifactCursor>,
        utf8_carry: Vec<u8>,
        cx: &mut gpui::Context<Self>,
    ) {
        let binding = EvidenceRequestBinding {
            project_selection: self.selection,
            task: item.task,
            task_revision: item.task_revision,
            selection,
            expected_offset: cursor.as_ref().map_or(0, |cursor| cursor.byte_offset),
        };
        let expected_cursor = cursor.clone();
        let data = self.data.clone();
        let Some(state) = self.evidence_artifact.as_mut() else {
            return;
        };
        state.loading = true;
        state.error = None;
        state.task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_evidence_artifact_page(selection, cursor).await;
            this.update(cx, |view, cx| {
                view.finish_evidence_page(binding, expected_cursor, utf8_carry, result, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn finish_evidence_page(
        &mut self,
        binding: EvidenceRequestBinding,
        expected_cursor: Option<hull_core::WorkEvidenceArtifactCursor>,
        utf8_carry: Vec<u8>,
        result: Result<hull_runtime::WorkEvidenceArtifactRead, ProjectLoadError>,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.has_current_item(
            binding.project_selection,
            binding.task,
            binding.task_revision,
            Some(binding.selection.outcome_revision),
        ) {
            return;
        }
        let Some(state) = self
            .evidence_artifact
            .as_mut()
            .filter(|state| state.selection == Some(binding.selection))
        else {
            return;
        };
        if !state.loading || state.next != expected_cursor {
            return;
        }
        state.loading = false;
        match result {
            Ok(hull_runtime::WorkEvidenceArtifactRead::Page(page)) => apply_evidence_page(
                state,
                page,
                binding.selection,
                binding.expected_offset,
                &expected_cursor,
                utf8_carry,
            ),
            Ok(hull_runtime::WorkEvidenceArtifactRead::Unavailable(reason)) => {
                clear_evidence_unavailable(state, reason)
            }
            Err(error) => apply_evidence_error(state, &error),
        }
        cx.notify();
    }

    fn render_evidence_reference(
        &self,
        item: &ProjectCompletedWorkItem,
        evidence_index: u64,
        shell: &gpui::WeakEntity<CompletedResults>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(crate::shell::spacing::XXXS))
            .child(
                div()
                    .text_size(px(crate::shell::META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Evidence reference {}",
                        evidence_index.saturating_add(1)
                    )),
            )
            .child(self.render_evidence_action(item, evidence_index, shell, cx));
        if let Some(state) = self.selected_evidence_state(item, evidence_index) {
            row = row.child(render_evidence_page(state, cx));
        }
        row.into_any_element()
    }

    fn selected_evidence_state(
        &self,
        item: &ProjectCompletedWorkItem,
        evidence_index: u64,
    ) -> Option<&EvidenceArtifactContinuation> {
        let outcome_revision = item.outcome_revision?;
        let selection = WorkEvidenceArtifactSelection {
            project: self.selection.project(),
            task: item.task,
            outcome_revision,
            evidence_index,
        };
        self.evidence_artifact
            .as_ref()
            .filter(|state| state.selection == Some(selection))
    }

    fn render_evidence_action(
        &self,
        item: &ProjectCompletedWorkItem,
        evidence_index: u64,
        shell: &gpui::WeakEntity<CompletedResults>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        let selected = self.selected_evidence_state(item, evidence_index);
        let Some(label) = evidence_action_label(selected) else {
            return div().into_any_element();
        };
        let task_item = item.clone();
        let refresh = selected.is_some_and(|state| state.error == Some(ContinuationError::Changed));
        let disabled = self.task.is_some()
            || self.accepting.is_some()
            || selected.is_some_and(|state| state.loading)
            || self
                .details
                .get(&item.task)
                .and_then(|detail| detail.outcome.as_ref())
                .is_some_and(|outcome| outcome.loading);
        let selector = format!("completed-result-evidence-{}-{evidence_index}", item.task);
        let weak = shell.clone();
        Button::new(selector.clone())
            .debug_selector(move || selector.clone())
            .label(label)
            .small()
            .ghost()
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                let task_item = task_item.clone();
                weak.update(cx, move |results, cx| {
                    results.focus.focus(window, cx);
                    if refresh {
                        results.refresh(cx);
                    } else {
                        results.load_evidence_artifact_page(&task_item, evidence_index, cx);
                    }
                })
                .ok();
            })
            .into_any_element()
    }
}

pub(in crate::shell) fn render_outcome_status(
    item: &ProjectCompletedWorkItem,
    detail: &OutcomeContinuation,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let message = match detail.error {
        Some(ContinuationError::Changed) => Some("This result changed. Refresh completed results."),
        Some(ContinuationError::Request) => {
            Some("Couldn't load the next outcome page. Loaded text is preserved.")
        }
        None if detail.next.is_some() => Some("More outcome pages are available."),
        None if detail.content == OutcomeContentState::Loaded => {
            Some("Outcome pages are fully loaded.")
        }
        None => None,
    };
    let mut status = div().flex().flex_col().gap(px(crate::shell::spacing::XXXS));
    if let Some(message) = message {
        status = status.child(
            div()
                .text_size(px(crate::shell::META_SIZE))
                .text_color(if detail.error.is_some() {
                    theme.status_error
                } else {
                    theme.text_muted
                })
                .child(message),
        );
    }
    if let Some(total) = detail.total_evidence {
        status = status.child(
            div()
                .text_size(px(crate::shell::META_SIZE))
                .text_color(theme.text_muted)
                .child(format!(
                    "Evidence references loaded: {} of {total}.",
                    detail.evidence.len()
                )),
        );
    }
    for evidence_index in 0..detail.evidence.len() {
        let Ok(evidence_index) = u64::try_from(evidence_index) else {
            continue;
        };
        status = status.child(model.render_evidence_reference(item, evidence_index, shell, cx));
    }
    status.into_any_element()
}

fn evidence_action_label(state: Option<&EvidenceArtifactContinuation>) -> Option<&'static str> {
    match state {
        Some(state) if state.loading => Some("Loading evidence…"),
        Some(state) if state.error == Some(ContinuationError::Changed) => {
            Some("Refresh completed results")
        }
        Some(state) if state.error == Some(ContinuationError::Request) => {
            Some("Retry evidence page")
        }
        Some(state) if state.unavailable.is_some() => None,
        Some(state) if state.next.is_some() => Some("Load next evidence page"),
        Some(state) if state.bytes.is_some() => None,
        Some(_) | None => Some("Read evidence"),
    }
}

fn render_evidence_page(
    state: &EvidenceArtifactContinuation,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let mut page = div().flex().flex_col().gap(px(crate::shell::spacing::XXXS));
    if state.loading {
        page = page.child(evidence_message("Loading evidence page…", theme.text_muted));
    }
    if let Some(reason) = state.unavailable {
        page = page.child(evidence_message(
            unavailable_message(reason),
            theme.text_muted,
        ));
    }
    if let Some(error) = state.error {
        page = page.child(evidence_error_message(error, theme));
    }
    if state.bytes.is_some() {
        page = page.child(render_evidence_bytes(state, theme));
    }
    page.into_any_element()
}

fn evidence_error_message(
    error: ContinuationError,
    theme: crate::theme::Theme,
) -> gpui::AnyElement {
    let message = match error {
        ContinuationError::Changed => "This evidence changed. Refresh completed results.",
        ContinuationError::Request => {
            "Couldn't load this evidence page. The last loaded page is still shown."
        }
    };
    evidence_message(message, theme.status_error)
}

fn render_evidence_bytes(
    state: &EvidenceArtifactContinuation,
    theme: crate::theme::Theme,
) -> gpui::AnyElement {
    let Some(bytes) = state.bytes.as_deref() else {
        return div().into_any_element();
    };
    let Ok(page_len) = u64::try_from(bytes.len()) else {
        return evidence_message("Evidence page size is unavailable.", theme.status_error);
    };
    let Some(total_bytes) = state.total_bytes else {
        return evidence_message("Evidence page metadata is unavailable.", theme.status_error);
    };
    let end = state.offset.saturating_add(page_len);
    let range = if bytes.is_empty() {
        "Evidence is empty (0 bytes).".to_owned()
    } else {
        format!(
            "Evidence bytes {}–{} of {total_bytes}.",
            state.offset.saturating_add(1),
            end
        )
    };
    let decoded = decode_evidence_text(&state.utf8_carry, bytes, state.next.is_some());
    let mut page = div()
        .id("completed-result-evidence-page")
        .role(gpui::Role::Group)
        .aria_label(range)
        .flex()
        .flex_col()
        .gap(px(crate::shell::spacing::XXXS))
        .child(
            div()
                .role(gpui::Role::Label)
                .text_size(px(crate::shell::META_SIZE))
                .child(decoded.text)
                .test_support(),
        );
    if !decoded.carry_out.is_empty() {
        page = page.child(evidence_message(
            "A UTF-8 character continues on the next evidence page.",
            theme.text_muted,
        ));
    }
    if decoded.invalid {
        page = page.child(evidence_message(
            "This authenticated evidence contains invalid UTF-8; only valid text is shown.",
            theme.status_error,
        ));
    }
    page.child(evidence_message(
        "Current bounded page only; up to 3 boundary bytes may complete split UTF-8 text.",
        theme.text_muted,
    ))
    .into_any_element()
}

fn evidence_message(message: &str, color: gpui::Rgba) -> gpui::AnyElement {
    div()
        .role(gpui::Role::Status)
        .aria_label(message.to_owned())
        .text_size(px(crate::shell::META_SIZE))
        .text_color(color)
        .child(message.to_owned())
        .into_any_element()
}

fn unavailable_message(reason: WorkEvidenceArtifactUnavailableReason) -> &'static str {
    match reason {
        WorkEvidenceArtifactUnavailableReason::MissingIntegrityCommitment => {
            "This evidence has no integrity commitment and cannot be read here."
        }
        WorkEvidenceArtifactUnavailableReason::UnsupportedCommitmentVersion => {
            "This evidence uses an unsupported integrity format and cannot be read here."
        }
    }
}

fn apply_evidence_page(
    state: &mut EvidenceArtifactContinuation,
    page: WorkEvidenceArtifactPage,
    selection: WorkEvidenceArtifactSelection,
    expected_offset: u64,
    input_cursor: &Option<hull_core::WorkEvidenceArtifactCursor>,
    utf8_carry: Vec<u8>,
) {
    if utf8_carry.len() > 3
        || !evidence_page_is_consistent(state, &page, selection, expected_offset, input_cursor)
    {
        clear_evidence_state(state, ContinuationError::Changed);
        return;
    }
    state.offset = page.byte_offset;
    state.total_bytes = Some(page.total_bytes);
    state.bytes = Some(page.bytes);
    state.utf8_carry = utf8_carry;
    state.next = page.next_cursor;
    state.unavailable = None;
    state.error = None;
}

struct DecodedEvidenceText {
    text: String,
    carry_out: Vec<u8>,
    invalid: bool,
}

fn decode_evidence_text(prefix: &[u8], page: &[u8], has_next: bool) -> DecodedEvidenceText {
    let mut bytes = Vec::with_capacity(prefix.len().saturating_add(page.len()));
    bytes.extend_from_slice(prefix);
    bytes.extend_from_slice(page);
    match std::str::from_utf8(&bytes) {
        Ok(text) => DecodedEvidenceText {
            text: text.to_owned(),
            carry_out: Vec::new(),
            invalid: false,
        },
        Err(error) => {
            let valid_up_to = error.valid_up_to();
            let Ok(valid_text) = std::str::from_utf8(&bytes[..valid_up_to]) else {
                return DecodedEvidenceText {
                    text: String::new(),
                    carry_out: Vec::new(),
                    invalid: true,
                };
            };
            let incomplete = &bytes[valid_up_to..];
            if error.error_len().is_none() && has_next && incomplete.len() <= 3 {
                DecodedEvidenceText {
                    text: valid_text.to_owned(),
                    carry_out: incomplete.to_vec(),
                    invalid: false,
                }
            } else {
                DecodedEvidenceText {
                    text: valid_text.to_owned(),
                    carry_out: Vec::new(),
                    invalid: true,
                }
            }
        }
    }
}

fn evidence_page_is_consistent(
    state: &EvidenceArtifactContinuation,
    page: &WorkEvidenceArtifactPage,
    selection: WorkEvidenceArtifactSelection,
    expected_offset: u64,
    input_cursor: &Option<hull_core::WorkEvidenceArtifactCursor>,
) -> bool {
    let Ok(page_len) = u64::try_from(page.bytes.len()) else {
        return false;
    };
    let Some(end) = page.byte_offset.checked_add(page_len) else {
        return false;
    };
    page.selection == selection
        && page.byte_offset == expected_offset
        && page.bytes.len() <= WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES as usize
        && state
            .total_bytes
            .is_none_or(|total| total == page.total_bytes)
        && end <= page.total_bytes
        && (!page.bytes.is_empty() || (page.total_bytes == 0 && page.byte_offset == 0))
        && page.next_cursor.is_some() == (end < page.total_bytes)
        && page
            .next_cursor
            .as_ref()
            .is_none_or(|cursor| cursor.selection == selection && cursor.byte_offset == end)
        && page.next_cursor.as_ref() != input_cursor.as_ref()
}

fn apply_evidence_error(state: &mut EvidenceArtifactContinuation, error: &ProjectLoadError) {
    if error.is_revision_conflict() {
        clear_evidence_state(state, ContinuationError::Changed);
    } else {
        state.error = Some(ContinuationError::Request);
    }
}

fn clear_evidence_unavailable(
    state: &mut EvidenceArtifactContinuation,
    reason: WorkEvidenceArtifactUnavailableReason,
) {
    state.offset = 0;
    state.total_bytes = None;
    state.bytes = None;
    state.utf8_carry.clear();
    state.next = None;
    state.unavailable = Some(reason);
    state.error = None;
}

fn clear_evidence_state(state: &mut EvidenceArtifactContinuation, error: ContinuationError) {
    state.offset = 0;
    state.total_bytes = None;
    state.bytes = None;
    state.utf8_carry.clear();
    state.next = None;
    state.unavailable = None;
    state.error = Some(error);
}

#[cfg(test)]
mod tests;
