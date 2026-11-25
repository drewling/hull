mod outcome_status;

pub(in crate::shell) use outcome_status::render_outcome_status;

use super::{
    CompletedResults, ContinuationError, EvidenceArtifactContinuation, OutcomeContentState,
};
use crate::theme::ActiveHullTheme as _;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::TestSupportExt;
use hull_core::{ProjectCompletedWorkItem, WorkEvidenceArtifactSelection};

const EVIDENCE_PAGE_CHARS: usize = 2_000;

#[cfg(test)]
mod tests;

impl CompletedResults {
    fn load_evidence(
        &mut self,
        item: &ProjectCompletedWorkItem,
        index: u64,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(outcome_revision) = item.outcome_revision else {
            return;
        };
        if self.task.is_some() || self.accepting.is_some() {
            return;
        }
        let Some(outcome) = self
            .details
            .get(&item.task)
            .and_then(|detail| detail.outcome.as_ref())
        else {
            return;
        };
        if outcome.content != OutcomeContentState::Loaded
            || outcome.loading
            || usize::try_from(index)
                .ok()
                .is_none_or(|index| index >= outcome.evidence.len())
        {
            return;
        }
        let selection = WorkEvidenceArtifactSelection {
            project: self.selection.project(),
            task: item.task,
            outcome_revision,
            evidence_index: index,
        };
        let project_selection = self.selection;
        let task_revision = item.task_revision;
        let data = self.data.clone();
        self.evidence_artifact = Some(EvidenceArtifactContinuation {
            selection: Some(selection),
            loading: true,
            visible_chars: EVIDENCE_PAGE_CHARS,
            ..EvidenceArtifactContinuation::default()
        });
        if let Some(state) = self.evidence_artifact.as_mut() {
            state.task = Some(cx.spawn(async move |this, cx| {
                let result = data.work_evidence_text(selection).await;
                this.update(cx, |view, cx| {
                    if !view.has_current_item(
                        project_selection,
                        selection.task,
                        task_revision,
                        Some(outcome_revision),
                    ) {
                        return;
                    }
                    let Some(state) = view
                        .evidence_artifact
                        .as_mut()
                        .filter(|state| state.selection == Some(selection) && state.loading)
                    else {
                        return;
                    };
                    state.loading = false;
                    match result {
                        Ok((sender, text)) => {
                            let sender: String = crate::transcript::without_control_and_bidi(
                                sender.as_deref().unwrap_or_default(),
                            )
                            .chars()
                            .take(40)
                            .collect();
                            state.text = Some(if sender.trim().is_empty() {
                                text
                            } else {
                                format!("{}: {text}", sender.trim())
                            });
                        }
                        Err(error) => {
                            state.error = Some(if error.is_revision_conflict() {
                                ContinuationError::Changed
                            } else {
                                ContinuationError::Request
                            });
                        }
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    fn render_evidence_reference(
        &self,
        item: &ProjectCompletedWorkItem,
        (index, artifact): (u64, &hull_core::ArtifactRef),
        shell: &gpui::WeakEntity<CompletedResults>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        let Some(outcome_revision) = item.outcome_revision else {
            return div().into_any_element();
        };
        let selection = WorkEvidenceArtifactSelection {
            project: self.selection.project(),
            task: item.task,
            outcome_revision,
            evidence_index: index,
        };
        let path = artifact.path.as_str();
        let conversation = path.contains("/work-evidence/");
        let unsupported = !conversation
            && artifact
                .media_type
                .as_deref()
                .is_some_and(|media_type| !media_type.starts_with("text/"));
        let name = crate::transcript::without_control_and_bidi(if conversation {
            "Conversation evidence"
        } else {
            path.rsplit('/').next().unwrap_or("Evidence")
        });
        let name = if name.is_empty() {
            "Evidence".to_owned()
        } else {
            name
        };
        let state = self
            .evidence_artifact
            .as_ref()
            .filter(|state| state.selection == Some(selection));
        let selected = state.is_some();
        let task_item = item.clone();
        let weak = shell.clone();
        let theme = cx.hull_theme();
        let row = Button::new(format!("completed-result-evidence-{}-{index}", item.task))
            .debug_selector(|| "completed-result-evidence-action".to_owned())
            .accessibility_label(name.clone())
            .outline()
            .w(px(crate::theme::RESULT_EVIDENCE_WIDTH))
            .h(px(crate::theme::RESULT_EVIDENCE_HEIGHT))
            .disabled(state.is_some_and(|state| state.loading))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::spacing::XS))
                    .child(Icon::new(IconName::FileText).size(px(crate::theme::ICON_SIZE)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(crate::theme::BODY_SIZE))
                            .child(name),
                    )
                    .child(
                        Icon::new(if selected {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(crate::theme::ICON_SIZE)),
                    ),
            )
            .on_click(move |_, window, cx| {
                let task_item = task_item.clone();
                weak.update(cx, move |results, cx| {
                    results.focus.focus(window, cx);
                    if selected {
                        results.evidence_artifact = None;
                        cx.notify();
                    } else if unsupported {
                        results.evidence_artifact = Some(EvidenceArtifactContinuation {
                            selection: Some(selection),
                            text: Some("This file type can’t be previewed.".to_owned()),
                            visible_chars: EVIDENCE_PAGE_CHARS,
                            ..EvidenceArtifactContinuation::default()
                        });
                        cx.notify();
                    } else {
                        results.load_evidence(&task_item, index, cx);
                    }
                })
                .ok();
            });
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(crate::theme::spacing::SM))
            .child(row);
        if let Some(state) = state {
            if let Some(text) = &state.text {
                let visible: String = text.chars().take(state.visible_chars).collect();
                content = content.child(
                    div()
                        .id("completed-result-evidence-content")
                        .role(gpui::Role::Label)
                        .aria_label(visible.clone())
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child(visible)
                        .test_support(),
                );
                if text.chars().count() > state.visible_chars {
                    let weak = shell.clone();
                    content = content.child(
                        Button::new(format!("evidence-more-{}-{index}", item.task))
                            .debug_selector(|| "completed-result-evidence-more".to_owned())
                            .label("Show more text")
                            .w(px(crate::theme::RESULT_EVIDENCE_MORE_WIDTH))
                            .h(px(crate::theme::CONTROL_HEIGHT))
                            .small()
                            .outline()
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |results, cx| {
                                    if let Some(state) = results
                                        .evidence_artifact
                                        .as_mut()
                                        .filter(|state| state.selection == Some(selection))
                                    {
                                        state.visible_chars =
                                            state.visible_chars.saturating_add(EVIDENCE_PAGE_CHARS);
                                        cx.notify();
                                    }
                                })
                                .ok();
                            }),
                    );
                }
            }
            if let Some(error) = state.error {
                let weak = shell.clone();
                let task_item = item.clone();
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::SM))
                        .child(
                            div()
                                .text_size(px(crate::theme::BODY_SIZE))
                                .text_color(theme.status_error)
                                .child("Couldn’t load evidence."),
                        )
                        .child(
                            Button::new(format!("evidence-retry-{}-{index}", item.task))
                                .label("Retry")
                                .small()
                                .outline()
                                .on_click(move |_, _, cx| {
                                    let task_item = task_item.clone();
                                    weak.update(cx, move |results, cx| {
                                        if error == ContinuationError::Changed {
                                            results.refresh(cx);
                                        } else {
                                            results.load_evidence(&task_item, index, cx);
                                        }
                                    })
                                    .ok();
                                }),
                        ),
                );
            }
        }
        content.into_any_element()
    }
}
