use crate::{Actor, ArtifactRef, DecisionId, EventCursor, EventId, ProjectId, RunId, TaskId};
use serde::{Deserialize, Serialize};

crate::ids::revision!(AwayPolicyRevision);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceMode {
    Present,
    Away,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayPolicy {
    pub revision: AwayPolicyRevision,
    pub mode: PresenceMode,
    pub active_interval: Option<crate::AwayIntervalId>,
}

impl Default for AwayPolicy {
    fn default() -> Self {
        Self {
            revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            active_interval: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayInterval {
    pub id: crate::AwayIntervalId,
    pub policy_revision: AwayPolicyRevision,
    pub started_at: crate::Timestamp,
    pub start_cursor: EventCursor,
    pub ended: Option<AwayIntervalEnd>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayIntervalEnd {
    pub returned_at: crate::Timestamp,
    pub end_cursor: EventCursor,
    pub policy_revision: AwayPolicyRevision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetPresenceInput {
    pub command_id: crate::CommandId,
    pub actor: Actor,
    pub expected_revision: AwayPolicyRevision,
    pub mode: PresenceMode,
    pub interval: Option<crate::AwayIntervalId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AwayPolicyEvent {
    AwayStarted {
        interval: crate::AwayIntervalId,
        policy_revision: AwayPolicyRevision,
    },
    Returned {
        interval: crate::AwayIntervalId,
        policy_revision: AwayPolicyRevision,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayBriefingInput {
    pub interval: crate::AwayIntervalId,
    pub actor: Actor,
    pub authorized_projects: Vec<ProjectId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayBriefing {
    pub interval: crate::AwayIntervalId,
    pub high_water: EventCursor,
    pub items: Vec<BriefingItem>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefingKind {
    WorkCompleted,
    DecisionAnswered,
    Failure,
    Blocked,
    Waiting,
    Interrupted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BriefingItem {
    /// Stable across reloads, including for items captured at the start of an Away interval.
    pub id: String,
    pub occurred_at: crate::Timestamp,
    pub event: Option<EventId>,
    pub cursor: EventCursor,
    pub project: ProjectId,
    pub kind: BriefingKind,
    pub task: Option<TaskId>,
    pub decision: Option<DecisionId>,
    pub run: Option<RunId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub evidence: Vec<ArtifactRef>,
}

#[cfg(test)]
mod tests {
    use super::AwayPolicyRevision;

    #[test]
    fn revision_deserialization_rejects_zero() {
        assert!(serde_json::from_str::<AwayPolicyRevision>("0").is_err());
        assert_eq!(
            serde_json::from_str::<AwayPolicyRevision>("2")
                .unwrap()
                .get(),
            2
        );
    }
}
