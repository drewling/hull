use super::*;
use crate::decisions_view::DecisionsView;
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
                    .map(move |decision| (decision, row.run))
            })
            .collect();
        let window = self.window;
        let target = self.target;
        let (Some(project), false) = (target.project, decisions.is_empty()) else {
            return;
        };
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            // The window or transcript may have closed before this deferred update.
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |this, cx| {
                        if this.target != target {
                            return;
                        }
                        for (decision, run) in decisions {
                            if this.question_answers.contains_key(&decision) {
                                continue;
                            }
                            let data = this.data.for_project(project, "");
                            let answer = cx.new(|cx| {
                                DecisionsView::new_inline(
                                    data,
                                    (project, target.seat, run),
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

    pub(crate) fn refresh_questions(&mut self, decisions: &[DecisionId], cx: &mut Context<Self>) {
        for decision in decisions {
            if let Some(answer) = self.question_answers.get(decision) {
                answer.update(cx, |answer, cx| answer.refresh_inline_answer(cx));
            }
        }
    }
}

fn question_decision(result: &ToolResult) -> Option<DecisionId> {
    presentation::inbox_question_result_for_tool_result(result)?.decision
}

pub(super) fn render_question_answers(
    row: &TranscriptRow,
    pairs: &TranscriptToolPairs,
    answers: &HashMap<DecisionId, gpui::Entity<DecisionsView>>,
) -> gpui::Div {
    let mut content = div().w_full().flex().flex_col();
    for decision in row_question_decisions(row, pairs) {
        if let Some(answer) = answers.get(&decision) {
            content = content.child(answer.clone());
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
