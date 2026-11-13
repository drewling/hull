use hull_core::TaskId;
use rusqlite::{OptionalExtension, params};

use super::briefing_text;
use crate::StoreError;

pub(super) fn work_briefing_context(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    task: TaskId,
) -> Result<WorkBriefingContext, StoreError> {
    transaction
        .query_row(
            "SELECT title,outcome,outcome_result FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map(Option::unwrap_or_default)
        .map_err(StoreError::from)
}

type WorkBriefingContext = (Option<String>, Option<String>, Option<String>);

pub(super) fn answer_detail(
    snapshot: &hull_core::DecisionSnapshot,
    answer: &hull_core::DecisionAnswer,
) -> Option<String> {
    let option = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option)
        .map(|option| option.label.clone());
    let response = match &answer.payload {
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Text(value),
        } => Some(value.clone()),
        hull_core::DecisionResponsePayload::ResolveBlock { answer } => Some(answer.clone()),
        hull_core::DecisionResponsePayload::Reject { reason } => reason.clone(),
        hull_core::DecisionResponsePayload::Approve => Some("Approved".to_owned()),
        hull_core::DecisionResponsePayload::Defer { until } => {
            until.map(|until| format!("Deferred until {}", until.as_utc()))
        }
    };
    let mut unique = Vec::new();
    for part in option
        .into_iter()
        .chain(response)
        .filter(|part| !part.trim().is_empty())
    {
        if !unique.contains(&part) {
            unique.push(part);
        }
    }
    (!unique.is_empty()).then(|| briefing_text(&unique.join(" · ")))
}
