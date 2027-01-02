use crate::{ContinuationStop, DecisionAnswer, DecisionId, DecisionSnapshot, Timestamp};
use serde::{Deserialize, Serialize};

/// A compact decision-history kind, not a copy of decision state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionActivityKind {
    Opened,
    Answered,
    Cancelled,
}

/// One scoped decision-history item, ordered by activity ID.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionActivity {
    pub id: u64,
    pub at: Timestamp,
    pub kind: DecisionActivityKind,
    pub answer_label: Option<String>,
    pub reason: Option<String>,
}

/// Current decision state and the exact answer accepted by the Store, if any.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub snapshot: DecisionSnapshot,
    pub answer: Option<DecisionAnswer>,
    pub continuation_stop: Option<ContinuationStop>,
}

/// Which decisions are shown in the user's inbox.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionInboxFilter {
    WaitingOnYou,
    Answered,
}

/// A bounded page of decisions and its continuation cursor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionInboxPage {
    pub decisions: Vec<DecisionSnapshot>,
    /// Set aside hides an open revision from the default list, not from the Inbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<DecisionId>,
    pub next_after_id: Option<DecisionId>,
}

/// A bounded page of decision activity in chronological display order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionHistoryPage {
    pub items: Vec<DecisionActivity>,
    pub next_before_id: Option<u64>,
}
