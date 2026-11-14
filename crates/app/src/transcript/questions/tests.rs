use super::*;
use hull_core::{ContentBlock, ToolOutcome};

mod continuation;
mod host;

#[test]
fn recorded_question_extracts_decision_without_trusting_other_results() {
    let decision = DecisionId::new();
    let result = ToolResult::new(
        ToolCallId::new(),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: serde_json::json!({"decision_id": decision, "outcome": "recorded"})
                    .to_string(),
            }],
        },
    );
    assert_eq!(question_decision(&result), Some(decision));
    let unrelated = ToolResult::new(
        ToolCallId::new(),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "other result".into(),
            }],
        },
    );
    assert_eq!(question_decision(&unrelated), None);
}
