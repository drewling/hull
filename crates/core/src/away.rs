use crate::{Actor, ArtifactRef, DecisionId, EventCursor, EventId, ProjectId, RunId, TaskId};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct AwayPolicyRevision(NonZeroU64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("away policy revision must be greater than zero")]
pub struct InvalidAwayPolicyRevision;

impl AwayPolicyRevision {
    pub const FIRST: Self = Self(NonZeroU64::MIN);

    /// Creates a revision from a positive integer.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidAwayPolicyRevision`] when `value` is zero.
    pub fn new(value: u64) -> Result<Self, InvalidAwayPolicyRevision> {
        NonZeroU64::new(value)
            .map(Self)
            .ok_or(InvalidAwayPolicyRevision)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .map(Self)
    }
}

impl<'de> Deserialize<'de> for AwayPolicyRevision {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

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
pub struct BriefingPageInput {
    pub interval: crate::AwayIntervalId,
    pub actor: Actor,
    pub authorized_projects: Vec<ProjectId>,
    pub cursor: Option<BriefingCursor>,
    pub limit: usize,
}

/// Opaque continuation token. Store owns its encoding and validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BriefingCursor(String);

impl BriefingCursor {
    #[must_use]
    pub fn as_encoded(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn from_encoded(value: String) -> Self {
        Self(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BriefingPage {
    pub interval: crate::AwayIntervalId,
    pub high_water: EventCursor,
    pub items: Vec<BriefingItem>,
    pub next: Option<BriefingCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<BriefingIncomplete>,
}

/// Describes the exact scope boundary when a briefing scan stops at an unreadable event.
///
/// `projects_not_fully_scanned` includes the blocking project's unscanned suffix and every
/// authorized project that was not reached. Incomplete pages never include a continuation cursor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BriefingIncomplete {
    pub blocked_project: crate::ProjectId,
    pub blocked_cursor: EventCursor,
    pub payload_bytes: usize,
    pub payload_limit_bytes: usize,
    pub blocker_project_scanned_through: Option<EventCursor>,
    pub fully_scanned_projects: Vec<crate::ProjectId>,
    pub projects_not_fully_scanned: Vec<crate::ProjectId>,
    pub tool_activity_may_be_incomplete: bool,
    /// True when the visible page limit hid additional items from the folded prefix.
    pub additional_items_omitted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefingKind {
    WorkCompleted,
    DecisionAnswered,
    Failure,
    Blocked,
    Waiting,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BriefingItem {
    pub event: EventId,
    pub cursor: EventCursor,
    pub project: ProjectId,
    pub kind: BriefingKind,
    pub task: Option<TaskId>,
    pub decision: Option<DecisionId>,
    pub run: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub evidence: Vec<ArtifactRef>,
    #[serde(default)]
    pub tool_activity: Vec<crate::ToolActivitySummary>,
}

#[cfg(test)]
mod tests {
    use super::{AwayPolicy, AwayPolicyRevision, InvalidAwayPolicyRevision, PresenceMode};

    #[test]
    fn revision_is_positive_checked_and_initial_policy_is_present() {
        assert_eq!(AwayPolicyRevision::new(0), Err(InvalidAwayPolicyRevision));
        assert_eq!(AwayPolicyRevision::FIRST.get(), 1);
        assert_eq!(AwayPolicyRevision::new(u64::MAX).unwrap().next(), None);
        assert_eq!(AwayPolicy::default().mode, PresenceMode::Present);
        assert_eq!(AwayPolicy::default().active_interval, None);
    }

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
