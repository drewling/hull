use crate::{Actor, ArtifactRef, DecisionId, ProjectId, RunId, TaskId};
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
    pub ended: Option<AwayIntervalEnd>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayIntervalEnd {
    pub returned_at: crate::Timestamp,
    pub policy_revision: AwayPolicyRevision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetPresenceInput {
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
    pub authorized_projects: Vec<ProjectId>,
    /// Include project-free Hull decisions for a locally authorized user.
    pub include_host: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayBriefing {
    pub interval: crate::AwayIntervalId,
    pub items: Vec<BriefingItem>,
}

/// One bounded Away briefing read, optionally continued from a prior page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayBriefingPageInput {
    /// Interval and caller-authorized project scope; Runtime reauthorizes it on each page.
    pub briefing: AwayBriefingInput,
    /// Signed continuation returned by the preceding page, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// An ordered segment of an Away briefing and its explicit continuation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayBriefingPage {
    /// Away interval represented by the page.
    pub interval: crate::AwayIntervalId,
    /// Items in global briefing order.
    pub items: Vec<BriefingItem>,
    /// Signed continuation, absent only when the authorized briefing scope has no more items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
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
pub struct BriefingSeat {
    pub id: crate::SeatId,
    pub name: String,
    pub icon: Option<String>,
    /// True for the current assignee of a carried-over blocked task, not its historical actor.
    pub assigned: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BriefingItem {
    /// Stable across reloads, including for items captured at the start of an Away interval.
    pub id: String,
    pub occurred_at: crate::Timestamp,
    pub project: Option<ProjectId>,
    pub kind: BriefingKind,
    pub task: Option<TaskId>,
    pub decision: Option<DecisionId>,
    pub run: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<BriefingSeat>,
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
