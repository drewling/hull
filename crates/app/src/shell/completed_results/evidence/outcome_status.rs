use super::super::OutcomeContinuation;
use super::{CompletedResults, ContinuationError, OutcomeContentState};
use crate::theme::ActiveHullTheme as _;
use gpui::{IntoElement, ParentElement, Styled, div, px};
use hull_core::ProjectCompletedWorkItem;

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
