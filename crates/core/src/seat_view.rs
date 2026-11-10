use crate::{
    EventCursor, Message, PodId, ProjectId, RunId, SeatId, TaskId, Timestamp, UsageTotals,
};
use serde::{Deserialize, Serialize};

/// Whether a projected value is known to be present, absent, unsupported, or unresolved.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "availability", content = "value", rename_all = "snake_case")]
pub enum ViewAvailability<T> {
    Available(T),
    Unavailable,
    Unsupported,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    Waiting,
    Failed,
    Stale,
    Blocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "snake_case")]
pub enum SeatAttention {
    None,
    NeedsAttention { reason: AttentionReason },
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", content = "at", rename_all = "snake_case")]
pub enum LastActivity {
    NeverActive,
    At(Timestamp),
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatTaskSummary {
    pub id: TaskId,
    pub title: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionState {
    Running,
    Idle,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatView {
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: ViewAvailability<Option<PodId>>,
    pub display_name: String,
    pub execution: ExecutionState,
    pub attention: SeatAttention,
    pub current_task: ViewAvailability<Option<SeatTaskSummary>>,
    pub current_run: ViewAvailability<Option<RunId>>,
    pub route_label: ViewAvailability<Option<String>>,
    pub last_activity: LastActivity,
    pub usage: UsageTotals,
}

/// Complete project seat projection and the durable event cursor from one coherent snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatViewSnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub observed_at: Timestamp,
    /// Seats are authoritative only when this is `Available(())`.
    pub availability: ViewAvailability<()>,
    pub seats: Vec<SeatView>,
}

/// Opaque continuation for a stable, bounded transcript read. The high-water sequence and event
/// cursor are fixed by the first page, so later transcript commits do not shift an in-progress
/// pagination session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptCursor {
    // Matches RunContext: None is the project-free Hull lead.
    project: Option<ProjectId>,
    run: RunId,
    after_sequence: Option<u64>,
    high_water_sequence: u64,
    snapshot_cursor: EventCursor,
}

impl TranscriptCursor {
    #[must_use]
    pub const fn new(
        project: Option<ProjectId>,
        run: RunId,
        after_sequence: Option<u64>,
        high_water_sequence: u64,
        snapshot_cursor: EventCursor,
    ) -> Self {
        Self {
            project,
            run,
            after_sequence,
            high_water_sequence,
            snapshot_cursor,
        }
    }

    #[must_use]
    pub const fn project(self) -> Option<ProjectId> {
        self.project
    }

    #[must_use]
    pub const fn run(self) -> RunId {
        self.run
    }

    #[must_use]
    pub const fn after_sequence(self) -> Option<u64> {
        self.after_sequence
    }

    #[must_use]
    pub const fn high_water_sequence(self) -> u64 {
        self.high_water_sequence
    }

    #[must_use]
    pub const fn snapshot_cursor(self) -> EventCursor {
        self.snapshot_cursor
    }
}

/// Durable transcript message stored for a run and sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptRecord {
    pub run: RunId,
    pub sequence: u64,
    pub message: Message,
    /// Available on paged transcript reads for showing when the message was committed.
    #[serde(default)]
    pub committed_at: Option<Timestamp>,
}

/// One bounded page of durable transcript messages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptPage {
    /// None for the project-free Hull lead.
    pub project: Option<ProjectId>,
    pub run: RunId,
    pub snapshot_cursor: EventCursor,
    pub high_water_sequence: Option<u64>,
    pub records: Vec<crate::TranscriptRecord>,
    pub next_cursor: Option<TranscriptCursor>,
}
