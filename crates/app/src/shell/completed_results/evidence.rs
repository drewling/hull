mod outcome_status;

pub(in crate::shell) use outcome_status::render_outcome_status;

use super::CompletedResults;
use crate::{
    components::{ActionVariant, variant_button},
    theme::ActiveHullTheme as _,
};
use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};
use gpui_component::Icon;
use gpui_kit::assets::IconName;
use hull_core::{ProjectCompletedWorkItem, WorkEvidenceArtifactSelection};

const RESULT_EVIDENCE_WIDTH: f32 = 320.0;
const RESULT_EVIDENCE_HEIGHT: f32 = 36.0;

impl CompletedResults {
    fn render_evidence_reference(
        &self,
        item: &ProjectCompletedWorkItem,
        (index, artifact): (u64, &hull_core::ArtifactRef),
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        let (Some(outcome_revision), Some(seat)) = (item.outcome_revision, item.delivered_by)
        else {
            return div().into_any_element();
        };
        let selection = WorkEvidenceArtifactSelection {
            project: self.selection.project(),
            task: item.task,
            outcome_revision,
            evidence_index: index,
        };
        let path = artifact.path.as_str();
        let name = crate::format::without_control_and_bidi(if path.contains("/work-evidence/") {
            "Conversation evidence"
        } else {
            path.rsplit('/').next().unwrap_or("Evidence")
        });
        let name = if name.is_empty() {
            "Evidence".to_owned()
        } else {
            name
        };
        let glyph_color = cx.hull_theme().text_muted;
        let project_selection = self.selection;
        let action_context = self.action_context.clone();
        let task_item = item.clone();
        let weak = cx.weak_entity();
        variant_button(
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
                ),
        )
        .on_click(move |_, _, cx| {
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
                results.open_evidence(seat, selection, cx);
            })
            .ok();
        })
        .into_any_element()
    }
}
