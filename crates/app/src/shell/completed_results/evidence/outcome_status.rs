use super::super::OutcomeContinuation;
use super::{CompletedResults, ContinuationError};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, spacing};
use gpui::{
    FontWeight, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, div, px,
};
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
    let mut status = div().flex().flex_col().gap(px(spacing::XXXS));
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
    if !detail.evidence.is_empty() {
        status = status.child(
            div()
                .id(format!("completed-result-evidence-heading-{}", item.task))
                .role(Role::Heading)
                .aria_label("Evidence")
                .mt(px(spacing::MD - spacing::XXXS))
                .mb(px(spacing::XS - spacing::XXXS))
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child("Evidence"),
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
