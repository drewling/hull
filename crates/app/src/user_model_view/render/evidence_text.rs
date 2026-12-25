use hull_core::{DecisionResponsePayload, DecisionValue};

/// What the user said and the question it answered, from a stored answer or correction.
pub(super) fn evidence_parts(text: &str) -> (String, String) {
    if let Ok(correction) = serde_json::from_str::<serde_json::Value>(text)
        && let (Some(said), Some(question)) = (
            correction["user_correction"].as_str(),
            correction["question"].as_str(),
        )
    {
        return (said.to_owned(), question.to_owned());
    }
    let answer = text
        .strip_prefix("Question: ")
        .and_then(|rest| rest.split_once("\nAnswer: "));
    let Some((head, answer)) = answer else {
        return (text.to_owned(), String::new());
    };
    let question = head
        .split_once("\nChoice: ")
        .map_or(head, |(question, _)| question);
    let (answer, reason) = answer.split_once("\nReason: ").unwrap_or((answer, ""));
    let mut said = answer_copy(answer);
    if !reason.trim().is_empty() {
        said = format!("{said}\nReason: {reason}");
    }
    (said, question.to_owned())
}

fn answer_copy(text: &str) -> String {
    let Ok(payload) = serde_json::from_str::<DecisionResponsePayload>(text) else {
        return text.to_owned();
    };
    match payload {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(answer),
        }
        | DecisionResponsePayload::ResolveBlock { answer } => answer,
        DecisionResponsePayload::Approve => "Approved".to_owned(),
        DecisionResponsePayload::Reject { reason } => reason
            .filter(|reason| !reason.trim().is_empty())
            .map_or_else(
                || "Rejected".to_owned(),
                |reason| format!("Rejected: {reason}"),
            ),
        DecisionResponsePayload::Defer { until } => until.map_or_else(
            || "Deferred".to_owned(),
            |until| format!("Deferred until {until}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::evidence_parts;

    #[test]
    fn learned_evidence_leads_with_what_the_user_said() {
        use hull_core::{DecisionResponsePayload, DecisionValue};

        let answer = serde_json::to_string(&DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Use the mission folder".to_owned()),
        })
        .expect("decision payload serializes");
        let question = "Where should the work live?";

        assert_eq!(
            evidence_parts(&format!(
                "Question: {question}\nChoice: Keep\nAnswer: {answer}\nReason: "
            )),
            ("Use the mission folder".to_owned(), question.to_owned())
        );
        assert_eq!(
            evidence_parts(&format!(
                "Question: {question}\nAnswer: Here\nReason: Keep files together"
            ))
            .0,
            "Here\nReason: Keep files together"
        );
        let correction = serde_json::json!({
            "question": question,
            "automatic_answer": { "option": "Keep" },
            "user_correction": "Use a new folder",
        });
        assert_eq!(
            evidence_parts(&correction.to_string()),
            ("Use a new folder".to_owned(), question.to_owned())
        );
    }
}
