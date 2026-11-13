use super::*;
use crate::decisions_view::DecisionsView;
use crate::theme::ActiveHullTheme as _;
use hull_core::DecisionId;

#[cfg(test)]
mod tests;

impl TranscriptView {
    pub(crate) fn hide_question_answers(&self, cx: &mut Context<Self>) {
        for answer in self.question_answers.values() {
            answer.update(cx, |answer, _| answer.set_inline_visibility(false));
        }
    }

    pub(super) fn update_question_visibility(&self, cx: &mut Context<Self>) {
        let pairs = transcript_tool_pairs(&self.rows);
        let viewport = self.list.viewport_bounds();
        let visible: HashSet<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                self.list
                    .bounds_for_item(*index)
                    .is_some_and(|bounds| bounds.intersects(&viewport))
            })
            .flat_map(|(_, row)| row_question_decisions(row, &pairs))
            .collect();
        for (decision, answer) in &self.question_answers {
            answer.update(cx, |answer, _| {
                answer.set_inline_visibility(visible.contains(decision))
            });
        }
    }

    pub(super) fn prepare_question_answers(&self, cx: &mut Context<Self>) {
        let pairs = transcript_tool_pairs(&self.rows);
        let decisions: HashSet<_> = self
            .rows
            .iter()
            .flat_map(|row| {
                row_question_decisions(row, &pairs)
                    .into_iter()
                    .map(move |decision| (decision, row.run, row.message().id()))
            })
            .collect();
        let window = self.window;
        let target = self.target;
        if decisions.is_empty() {
            return;
        }
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            // The window or transcript may have closed before this deferred update.
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |this, cx| {
                        if this.target != target {
                            return;
                        }
                        for (decision, run, message) in decisions {
                            if this.question_answers.contains_key(&decision) {
                                continue;
                            }
                            let data = this.data.clone();
                            let answer = cx.new(|cx| {
                                DecisionsView::new_inline(
                                    data,
                                    (
                                        target.project,
                                        target.seat,
                                        run,
                                        message,
                                        hull_core::ToolCallId::from_uuid(decision.as_uuid()),
                                    ),
                                    decision,
                                    window,
                                    cx,
                                )
                            });
                            cx.observe(&answer, move |this, _, cx| {
                                let pairs = transcript_tool_pairs(&this.rows);
                                for (index, row) in this.rows.iter().enumerate() {
                                    if row_question_decisions(row, &pairs).contains(&decision) {
                                        this.list.splice(index..index + 1, 1);
                                    }
                                }
                                cx.notify();
                            })
                            .detach();
                            this.question_answers.insert(decision, answer);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .ok();
        });
    }

    pub(crate) fn refresh_questions(
        &mut self,
        decisions: Option<&[DecisionId]>,
        cx: &mut Context<Self>,
    ) {
        for (decision, answer) in &self.question_answers {
            if decisions.is_none_or(|decisions| decisions.contains(decision)) {
                answer.update(cx, |answer, cx| answer.refresh_inline_answer(cx));
            }
        }
    }
}

fn question_decision(result: &ToolResult) -> Option<DecisionId> {
    presentation::inbox_question_result_for_tool_result(result)?.decision
}

/// Each question sits in its own raised card inside the message column, so it lines up with the
/// messages above and below it.
pub(super) fn render_question_answers(
    row: &TranscriptRow,
    pairs: &TranscriptToolPairs,
    answers: &HashMap<DecisionId, gpui::Entity<DecisionsView>>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut content = div().w_full().flex().flex_col();
    for decision in row_question_decisions(row, pairs) {
        if let Some(answer) = answers.get(&decision) {
            content = content.child(
                div()
                    .w_full()
                    .px(px(crate::theme::spacing::MD))
                    .py(px(crate::theme::spacing::XS))
                    .child(
                        div()
                            .w_full()
                            .p(px(crate::theme::spacing::MD))
                            .rounded(px(crate::theme::SURFACE_RADIUS))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.raised)
                            .child(answer.clone()),
                    ),
            );
        }
    }
    content
}

fn row_question_decisions(row: &TranscriptRow, pairs: &TranscriptToolPairs) -> Vec<DecisionId> {
    let mut decisions = Vec::new();
    for block in row.message().content() {
        if let ContentBlock::ToolCall(call) = block
            && call.name() == "project.ask_user"
            && let Some(decision) = pairs
                .results
                .get(&(row.run, call.id()))
                .and_then(question_decision)
            && decision.as_uuid() == call.id().as_uuid()
        {
            decisions.push(decision);
        }
    }
    decisions
}
