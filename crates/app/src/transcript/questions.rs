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

    pub(super) fn prepare_question_answers(&self, cx: &mut Context<Self>) {
        let decisions: HashSet<_> = self
            .rows
            .iter()
            .flat_map(|row| {
                row.message()
                    .into_iter()
                    .flat_map(|message| message.content())
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => question_decision(result),
                        _ => None,
                    })
            })
            .collect();
        if decisions.is_empty() {
            return;
        }
        let window = self.window;
        let target = self.target;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let result = window.update(cx, |_, window, cx| {
                weak.update(cx, |this, cx| {
                    if this.target != target {
                        return;
                    }
                    for decision in decisions {
                        if this.question_answers.contains_key(&decision) {
                            continue;
                        }
                        let data = this.data.clone();
                        let answer = cx.new(|cx| {
                            DecisionsView::new_inline(data, target.project, decision, window, cx)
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
            });
            if !matches!(result, Ok(Ok(()))) {
                tracing::debug!("Window or transcript closed before question preparation");
            }
        });
    }

    pub(crate) fn refresh_question_projects(
        &mut self,
        projects: &[hull_core::ProjectId],
        cx: &mut Context<Self>,
    ) {
        for answer in self.question_answers.values() {
            answer.update(cx, |answer, cx| {
                answer.refresh_inline_projects(projects, cx)
            });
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
    for block in row
        .message()
        .into_iter()
        .flat_map(|message| message.content())
    {
        let result = match block {
            ContentBlock::ToolCall(call) => pairs.results.get(&(row.run, call.id())),
            ContentBlock::ToolResult(result)
                if !pairs.paired_results.contains(&(row.run, result.call_id())) =>
            {
                Some(result)
            }
            _ => None,
        };
        if let Some(decision) = result.and_then(question_decision) {
            decisions.push(decision);
        }
    }
    decisions
}
