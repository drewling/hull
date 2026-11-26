use super::super::OutcomeContinuation;
use super::{CompletedResults, ContinuationError};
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
    for (index, artifact) in detail.evidence.iter().enumerate() {
        let Ok(index) = u64::try_from(index) else {
            continue;
        };
        status = status.child(model.render_evidence_reference(item, (index, artifact), shell, cx));
    }
    status.into_any_element()
}
