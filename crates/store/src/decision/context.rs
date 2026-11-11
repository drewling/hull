use crate::StoreError;
use hull_core::DecisionSnapshot;

pub(super) fn decision_answer_context(
    snapshot: &DecisionSnapshot,
    answer: &hull_core::DecisionAnswer,
) -> Result<Option<String>, StoreError> {
    let Some(option) = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option)
    else {
        return Err(StoreError::InvalidDecision);
    };
    let context = serde_json::json!({
        "question": &snapshot.request.question,
        "selected_option": &option.label,
        "response": &answer.payload,
        "note": &answer.note,
    });
    serde_json::to_string(&context)
        .map(Some)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn decision_cancellation_context(
    snapshot: &DecisionSnapshot,
    reason: &str,
) -> Result<Option<String>, StoreError> {
    let context = serde_json::json!({
        "kind": "cancelled",
        "decision": snapshot.request.id,
        "question": &snapshot.request.question,
        "reason": reason,
        "answer_supplied": false,
        "safe_next_step": "Do not infer an answer. Reassess whether the task can safely continue; otherwise ask a new question or report what is blocked.",
    });
    serde_json::to_string(&context)
        .map(Some)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}
