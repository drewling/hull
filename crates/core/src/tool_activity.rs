use crate::ToolOutcome;
use serde::{Deserialize, Serialize};

/// Returns one allowlisted category without retaining a raw tool name.
#[must_use]
pub fn classify_tool_name(name: &str) -> ToolActivityCategory {
    match name {
        "project.read_file"
        | "project.write_file"
        | "project.edit"
        | "project.grep"
        | "project.glob"
        | "project.list_dir"
        | "project.apply_patch" => ToolActivityCategory::ProjectFile,
        "shell" => ToolActivityCategory::Shell,
        "web_search" | "search_web" => ToolActivityCategory::WebSearch,
        "project.create_pod"
        | "project.rename_pod"
        | "project.set_seat_pod"
        | "project.delegate_work"
        | "project.handoff_work"
        | "project.complete_work"
        | "project.list_seats"
        | "project.read_seat_plan"
        | "project.create_routine" => ToolActivityCategory::Team,
        "skill" => ToolActivityCategory::Skill,
        _ if name.starts_with("mcp__") || name.starts_with("mcp.") => ToolActivityCategory::Mcp,
        _ => ToolActivityCategory::Other,
    }
}

/// Converts a provider or local result into a bounded, redaction-safe outcome.
#[must_use]
pub fn classify_tool_outcome(outcome: &ToolOutcome) -> ToolActivityOutcome {
    match outcome {
        ToolOutcome::Success { .. } => ToolActivityOutcome::Succeeded,
        ToolOutcome::Error { .. } => ToolActivityOutcome::Failed,
        ToolOutcome::Denied { .. } => ToolActivityOutcome::Denied,
        ToolOutcome::Unknown { .. } => ToolActivityOutcome::Unknown,
        ToolOutcome::Cancelled => ToolActivityOutcome::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_tool_name, classify_tool_outcome};
    use crate::{ToolActivityCategory, ToolActivityOutcome, ToolOutcome};

    #[test]
    fn tool_name_allowlist_collapses_unknown_names_without_retaining_them() {
        assert_eq!(
            classify_tool_name("project.read_file"),
            ToolActivityCategory::ProjectFile
        );
        assert_eq!(classify_tool_name("shell"), ToolActivityCategory::Shell);
        assert_eq!(
            classify_tool_name("project.delegate_work"),
            ToolActivityCategory::Team
        );
        assert_eq!(
            classify_tool_name("secret-server:private-tool"),
            ToolActivityCategory::Other
        );
    }

    #[test]
    fn raw_tool_outcome_details_are_reduced_to_bounded_values() {
        assert_eq!(
            classify_tool_outcome(&ToolOutcome::Denied {
                reason: "private authorization detail".to_owned(),
            }),
            ToolActivityOutcome::Denied
        );
        assert_eq!(
            classify_tool_outcome(&ToolOutcome::Error {
                code: "secret-code".to_owned(),
                message: "private failure detail".to_owned(),
            }),
            ToolActivityOutcome::Failed
        );
    }
}

/// Coarse, durable tool categories safe to show in an Away briefing.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolActivityCategory {
    ProjectFile,
    Shell,
    WebSearch,
    Team,
    Mcp,
    Skill,
    Other,
}

/// Bounded activity outcome safe to retain in the event journal.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolActivityOutcome {
    NotDispatched,
    Denied,
    Error,
    Cancelled,
    Admitted,
    Dispatched,
    Succeeded,
    Failed,
    Unknown,
}

/// Definitive outcomes for calls rejected before any effect intent was admitted.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallNoDispatchOutcome {
    NotDispatched,
    Denied,
    Error,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolActivitySummary {
    pub category: ToolActivityCategory,
    pub outcome: ToolActivityOutcome,
    pub count: u32,
}

impl From<ToolCallNoDispatchOutcome> for ToolActivityOutcome {
    fn from(value: ToolCallNoDispatchOutcome) -> Self {
        match value {
            ToolCallNoDispatchOutcome::NotDispatched => Self::NotDispatched,
            ToolCallNoDispatchOutcome::Denied => Self::Denied,
            ToolCallNoDispatchOutcome::Error => Self::Error,
            ToolCallNoDispatchOutcome::Cancelled => Self::Cancelled,
        }
    }
}
