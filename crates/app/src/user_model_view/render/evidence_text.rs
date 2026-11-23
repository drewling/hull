use hull_core::{DecisionResponsePayload, DecisionValue};

pub(super) fn format_evidence_text(text: &str) -> String {
    text.lines()
        .filter_map(|line| {
            let Some((label, value)) = line.split_once(": ") else {
                return Some(line.to_owned());
            };
            match label {
                "Answer" => Some(format!("Answer: {}", answer_copy(value))),
                "Reason" if value.trim().is_empty() => None,
                _ => Some(line.to_owned()),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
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
    use super::format_evidence_text;

    #[test]
    fn learned_evidence_shows_human_answers_and_hides_blank_reasons() {
        use hull_core::{DecisionResponsePayload, DecisionValue};

        let answer = serde_json::to_string(&DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Use the mission folder".to_owned()),
        })
        .expect("decision payload serializes");
        let evidence = format!(
            "Question: Where should the work live?\nChoice: Keep\nAnswer: {answer}\nReason: "
        );

        assert_eq!(
            format_evidence_text(&evidence),
            "Question: Where should the work live?\nChoice: Keep\nAnswer: Use the mission folder"
        );
    }

    #[test]
    fn learned_evidence_keeps_a_written_reason_and_readable_answer() {
        let evidence = "Question: Where should the work live?\nAnswer: Use the mission folder\nReason: Keep project files together";

        assert_eq!(format_evidence_text(evidence), evidence);
    }
}
