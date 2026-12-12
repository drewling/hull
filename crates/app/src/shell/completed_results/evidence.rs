mod outcome_status;

pub(in crate::shell) use outcome_status::render_outcome_status;

use super::{
    CompletedResults, ContinuationError, EvidenceArtifactContinuation, OutcomeContentState,
};
use crate::{
    components::{ActionVariant, variant_button},
    theme::ActiveHullTheme as _,
    toast_stack::ToastWindowExt as _,
};
use gpui::{
    AppContext, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, px,
};
use gpui_component::{Disableable, Icon, IconName};
use gpui_kit::TestSupportExt;
use hull_core::{ProjectCompletedWorkItem, WorkEvidenceArtifactSelection};
use std::rc::Rc;

const RESULT_EVIDENCE_WIDTH: f32 = 320.0;
const RESULT_EVIDENCE_HEIGHT: f32 = 36.0;
const RESULT_EVIDENCE_MORE_WIDTH: f32 = 132.0;

const EVIDENCE_PAGE_CHARS: usize = 2_000;
struct EvidenceErrorToast;

#[cfg(test)]
mod tests;

impl CompletedResults {
    fn load_evidence(
        &mut self,
        item: &ProjectCompletedWorkItem,
        index: u64,
        window: &mut gpui::Window,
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
        let window_handle = window.window_handle();
        if self
            .evidence_artifact
            .as_ref()
            .is_some_and(|state| state.error.is_some())
        {
            window.remove_toast::<EvidenceErrorToast>(cx);
        }
        let retry_item = item.clone();
        let action_context = self.action_context.clone();
        self.evidence_artifact = Some(EvidenceArtifactContinuation {
            selection: Some(selection),
            loading: true,
            visible_chars: EVIDENCE_PAGE_CHARS,
            ..EvidenceArtifactContinuation::default()
        });
        if let Some(state) = self.evidence_artifact.as_mut() {
            state.task =
                Some(cx.spawn(async move |this, cx| {
                    let result = data.work_evidence_text(selection).await;
                    cx.update_window(window_handle, |_, window, cx| {
                        this.update(cx, |view, cx| {
                            if !view.has_current_item(
                                project_selection,
                                selection.task,
                                task_revision,
                                Some(outcome_revision),
                            ) {
                                return;
                            }
                            let Some(state) = view.evidence_artifact.as_mut().filter(|state| {
                                state.selection == Some(selection) && state.loading
                            }) else {
                                return;
                            };
                            state.loading = false;
                            match result {
                                Ok((sender, text)) => {
                                    let sender: String = crate::format::without_control_and_bidi(
                                        sender.as_deref().unwrap_or_default(),
                                    )
                                    .chars()
                                    .take(40)
                                    .collect();
                                    state.text = Some(if sender.trim().is_empty() {
                                        text.into()
                                    } else {
                                        format!("{}: {text}", sender.trim()).into()
                                    });
                                }
                                Err(error) => {
                                    let error = Rc::new(if error.is_revision_conflict() {
                                        ContinuationError::Changed
                                    } else {
                                        ContinuationError::Request
                                    });
                                    state.error = Some(error.clone());
                                    if !action_context.is_cancelled() {
                                        Self::show_evidence_error(
                                            retry_item,
                                            (selection, error),
                                            action_context,
                                            window,
                                            cx,
                                        );
                                    }
                                }
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .ok();
                }));
        }
        cx.notify();
    }

    fn show_evidence_error(
        item: ProjectCompletedWorkItem,
        (selection, error): (WorkEvidenceArtifactSelection, Rc<ContinuationError>),
        action_context: tokio_util::sync::CancellationToken,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<EvidenceErrorToast>()
                .content(|| {
                    div()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child("Couldn’t load evidence.")
                        .into_any_element()
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let item = item.clone();
                    let error = error.clone();
                    let action_context = action_context.clone();
                    crate::components::toast_retry("evidence-retry").on_click(
                        move |_, window, cx| {
                            if action_context.is_cancelled() {
                                return;
                            }
                            weak.update(cx, |view, cx| {
                                view.retry_evidence(&item, selection, &error, window, cx);
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    fn retry_evidence(
        &mut self,
        item: &ProjectCompletedWorkItem,
        selection: WorkEvidenceArtifactSelection,
        error: &Rc<ContinuationError>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.evidence_artifact.as_ref().is_some_and(|state| {
            state.selection == Some(selection)
                && state
                    .error
                    .as_ref()
                    .is_some_and(|current| Rc::ptr_eq(current, error))
        }) {
            return;
        }
        if **error == ContinuationError::Changed {
            window.remove_toast::<EvidenceErrorToast>(cx);
            self.refresh(cx);
        } else {
            self.load_evidence(item, selection.evidence_index, window, cx);
        }
    }

    fn render_evidence_reference(
        &self,
        item: &ProjectCompletedWorkItem,
        (index, artifact): (u64, &hull_core::ArtifactRef),
        window: &gpui::Window,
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
        let name = crate::format::without_control_and_bidi(if conversation {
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
        let loading = state.is_some_and(|state| state.loading);
        let glyph_color = cx.hull_theme().text_muted;
        let project_selection = self.selection;
        let action_context = self.action_context.clone();
        let selected_slot = self
            .evidence_artifact
            .as_ref()
            .and_then(|state| state.selection);
        let rendered_artifact = artifact.clone();
        let task_item = item.clone();
        let weak = cx.weak_entity();
        let row = variant_button(
            format!("completed-result-evidence-{}-{index}", item.task),
            ActionVariant::Default,
        )
        .debug_selector(|| "completed-result-evidence-action".to_owned())
        .accessibility_label(name.clone())
        .w(px(RESULT_EVIDENCE_WIDTH))
        .max_w_full()
        .h(px(RESULT_EVIDENCE_HEIGHT))
        .px(px(crate::theme::spacing::COMPACT))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .disabled(loading)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::spacing::XS))
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(crate::theme::ICON_SIZE))
                        .text_color(glyph_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child(name),
                )
                .child(
                    crate::components::DisclosureChevron::new(
                        gpui::ElementId::Name(
                            format!("evidence-chevron-{}-{index}", item.task).into(),
                        ),
                        selected,
                        crate::theme::ICON_SIZE,
                    )
                    .color(glyph_color),
                ),
        )
        .on_click(move |_, window, cx| {
            weak.update(cx, |results, cx| {
                if action_context.is_cancelled()
                    || results.task.is_some()
                    || results.accepting.is_some()
                    || !results.has_current_item(
                        project_selection,
                        task_item.task,
                        task_item.task_revision,
                        Some(outcome_revision),
                    )
                {
                    return;
                }
                let live_slot = results.evidence_artifact.as_ref();
                if live_slot.and_then(|state| state.selection) != selected_slot
                    || live_slot
                        .is_some_and(|state| state.selection == Some(selection) && state.loading)
                    || !results
                        .details
                        .get(&task_item.task)
                        .and_then(|detail| detail.outcome.as_ref())
                        .is_some_and(|outcome| {
                            outcome.content == OutcomeContentState::Loaded
                                && usize::try_from(index)
                                    .ok()
                                    .and_then(|index| outcome.evidence.get(index))
                                    == Some(&rendered_artifact)
                        })
                {
                    return;
                }
                results.focus.focus(window, cx);
                if results
                    .evidence_artifact
                    .as_ref()
                    .is_some_and(|state| state.error.is_some())
                {
                    window.remove_toast::<EvidenceErrorToast>(cx);
                }
                if selected {
                    results.evidence_artifact = None;
                    cx.notify();
                } else if unsupported {
                    results.evidence_artifact = Some(EvidenceArtifactContinuation {
                        selection: Some(selection),
                        text: Some("This file type can’t be previewed.".into()),
                        visible_chars: EVIDENCE_PAGE_CHARS,
                        ..EvidenceArtifactContinuation::default()
                    });
                    cx.notify();
                } else {
                    results.load_evidence(&task_item, index, window, cx);
                }
            })
            .ok();
        });
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(if unsupported {
                crate::theme::spacing::XS
            } else {
                crate::theme::spacing::SM
            }))
            .child(row);
        if loading {
            let label = "Loading evidence…";
            content = content.child(crate::components::loading_status(
                "completed-result-evidence-loading",
                label,
                cx,
            ));
        }
        if let Some(error) = state.and_then(|state| state.error.clone())
            && !window.has_toast::<EvidenceErrorToast>(cx)
        {
            let item = item.clone();
            let action_context = self.action_context.clone();
            content = content.child(crate::components::error_state(
                "completed-result-evidence-content-retry",
                "Couldn’t load evidence.",
                false,
                cx.listener(move |view, _, window, cx| {
                    if !action_context.is_cancelled() {
                        view.retry_evidence(&item, selection, &error, window, cx);
                    }
                }),
                cx,
            ));
        }
        if let Some(state) = state
            && let Some(text) = &state.text
        {
            let visible: String = text.chars().take(state.visible_chars).collect();
            content = content.child(crate::components::DisclosureReveal::new(
                gpui::ElementId::Name(
                    format!("completed-result-evidence-reveal-{}-{index}", item.task).into(),
                ),
                div()
                    .id("completed-result-evidence-content")
                    .role(gpui::Role::Label)
                    .aria_label(visible.clone())
                    .text_size(px(crate::theme::BODY_SIZE))
                    .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                    .text_color(cx.hull_theme().text)
                    .child(visible)
                    .test_support(),
            ));
            let total_chars = text.chars().count();
            if total_chars > state.visible_chars {
                let weak = cx.weak_entity();
                let action_context = self.action_context.clone();
                let preview = text.clone();
                content = content.pb(px(crate::theme::spacing::XS)).child(
                    crate::components::action_button(
                        format!("evidence-more-{}-{index}-{:p}", item.task, preview.as_ptr()),
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Default,
                    )
                    .accessibility_label("Show more text")
                    .child(
                        div()
                            .text_size(px(crate::theme::BODY_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .child("Show more text"),
                    )
                    .w(px(RESULT_EVIDENCE_MORE_WIDTH))
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |results, cx| {
                            if !action_context.is_cancelled()
                                && let Some(state) =
                                    results.evidence_artifact.as_mut().filter(|state| {
                                        state.selection == Some(selection)
                                            && !state.loading
                                            && state.error.is_none()
                                            && state.visible_chars < total_chars
                                            && state
                                                .text
                                                .as_ref()
                                                .is_some_and(|text| Rc::ptr_eq(text, &preview))
                                    })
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
        content.into_any_element()
    }
}
