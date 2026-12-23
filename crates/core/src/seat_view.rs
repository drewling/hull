use crate::{Message, MessageId, PodId, ProjectId, RunId, SeatId, TaskId, Timestamp, UsageTotals};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewError {
    Unknown,
    Unavailable,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    Waiting,
    Failed,
    Stale,
    Blocked,
    /// A saved message cannot start because the seat's model is missing here.
    ModelUnavailable,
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

/// The pod a seat belongs to, named so a view can group seats without another read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatPod {
    pub id: PodId,
    pub name: String,
}

/// A chat holding a reply the user has not seen.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UnreadChat {
    /// None is Hull chat.
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub failed: bool,
    /// Nothing the request set in motion is still working or waiting.
    pub done: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatView {
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: Option<SeatPod>,
    pub display_name: String,
    pub icon: Option<String>,
    pub execution: ExecutionState,
    pub attention: SeatAttention,
    pub current_task: Result<Option<SeatTaskSummary>, ViewError>,
    pub current_run: Result<Option<RunId>, ViewError>,
    /// The run whose background command the seat can still stop after that run ended.
    pub background_run: Option<RunId>,
    pub route_label: Result<Option<String>, ViewError>,
    pub last_activity: LastActivity,
    pub usage: UsageTotals,
}

/// Complete project seat projection from one coherent snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatViewSnapshot {
    pub project: ProjectId,
    pub observed_at: Timestamp,
    /// Seats are authoritative only when this is `Ok(())`.
    pub availability: Result<(), ViewError>,
    pub seats: Vec<SeatView>,
}

/// One bounded durable seat projection page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatViewPage {
    #[serde(flatten)]
    pub snapshot: SeatViewSnapshot,
    pub next_cursor: Option<crate::ProjectSeatCursor>,
}

/// Opaque continuation for a stable, bounded transcript read. The high-water sequence is fixed
/// by the first page, so later transcript commits do not shift an in-progress pagination session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptCursor {
    // Matches RunContext: None is the project-free Hull lead.
    project: Option<ProjectId>,
    run: RunId,
    after_sequence: Option<u64>,
    high_water_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fragment: Option<TranscriptFragmentCursor>,
}

/// Position within one immutable serialized transcript message.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptFragmentCursor {
    pub sequence: u64,
    pub message: MessageId,
    pub offset: u64,
    pub total_bytes: u64,
}

impl TranscriptCursor {
    #[must_use]
    pub const fn new(
        project: Option<ProjectId>,
        run: RunId,
        after_sequence: Option<u64>,
        high_water_sequence: u64,
    ) -> Self {
        Self {
            project,
            run,
            after_sequence,
            high_water_sequence,
            fragment: None,
        }
    }

    #[must_use]
    pub const fn with_fragment(mut self, fragment: TranscriptFragmentCursor) -> Self {
        self.fragment = Some(fragment);
        self
    }

    #[must_use]
    pub const fn fragment(self) -> Option<TranscriptFragmentCursor> {
        self.fragment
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
}

/// Durable transcript message stored for a run and sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptRecord {
    pub run: RunId,
    pub sequence: u64,
    pub message: Message,
    /// Available on paged transcript reads for showing when the message was committed.
    pub committed_at: Option<Timestamp>,
}

/// Unverified UTF-8 bytes from a serialized message, not a partial `Message`.
/// Consecutive fragments must be concatenated and decoded only after the final fragment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptJsonFragment {
    pub sequence: u64,
    pub message: MessageId,
    pub offset: u64,
    pub total_bytes: u64,
    pub json: String,
    pub final_fragment: bool,
    pub committed_at: Option<Timestamp>,
}

/// One durable transcript message in a bounded page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptMessageBlock {
    pub sequence: u64,
    pub message: Message,
    pub committed_at: Option<Timestamp>,
}

/// A bounded page of complete messages or an explicitly unverified JSON fragment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptPage {
    /// None for the project-free Hull lead.
    pub project: Option<ProjectId>,
    pub run: RunId,
    pub high_water_sequence: Option<u64>,
    pub blocks: Vec<TranscriptMessageBlock>,
    /// Unverified serialized JSON. Assemble and validate all fragments before displaying a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment: Option<TranscriptJsonFragment>,
    pub next_cursor: Option<TranscriptCursor>,
}
/// The unsent composer state owned by one durable seat.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ComposerDraft {
    pub text: String,
    pub schedule: bool,
    pub token: Option<(usize, usize)>,
}
