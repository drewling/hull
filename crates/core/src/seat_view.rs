use crate::{
    Actor, ArtifactRef, CommandId, CostAmount, EventCursor, Generation, HeldDeliveryId, PodId,
    ProjectId, RunId, SeatId, TaskId, Timestamp, TokenUsage, UsageStatus,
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

/// Persisted lifecycle of a durable seat, independent of its current work state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatLifecycleState {
    Awake,
    IdlePending,
    Dormant,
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

/// Completeness of one usage dimension across all included attempts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageCoverage {
    Complete,
    Partial,
    Unknown,
}

/// Seat-level usage aggregate. `tokens` and `costs` are known subtotals, not assumed-complete
/// totals. Their coverage fields describe whether any included attempt lacks that dimension.
/// `total_tokens` is the provider-aware total for the token subtotal when cache-token semantics
/// are known: Anthropic cache read/write buckets are added to its uncached input, while `OpenAI`
/// cache buckets remain included in its reported input.
/// Cache read/write totals are present only when every included token report provides that field;
/// `Some(0)` is a reported zero and `None` means not reported or incomplete. The optional
/// cache-write bucket detail is aggregated only when every token record has compatible
/// provider-specific detail. Costs remain separated by currency. Catalog revisions are the sorted
/// distinct set of revisions represented by included usage records. `status` is the least certain
/// status among included records; an empty history uses `Unknown` coverage and status.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatUsage {
    pub status: UsageStatus,
    pub token_coverage: UsageCoverage,
    pub tokens: Option<TokenUsage>,
    /// Provider-aware input-plus-output total, or `None` when the total is ambiguous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    pub cost_coverage: UsageCoverage,
    pub costs: Vec<CostAmount>,
    pub catalog_revisions: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPolicy {
    Automatic,
    Paused,
}

/// Why an input was retained instead of being delivered to an occupant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldDeliveryReason {
    DeliveryPaused,
    HumanControlActive,
    SeatBusy,
    GenerationChanged,
    ControlStateUnknown,
}

/// Auditable reason an operator retired a held input without submitting it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldDeliveryRetirementReason {
    UserDiscarded,
    Superseded,
}

/// Typed origin for a held input. The command ID is the stable source identity; actor is a
/// displayable category and is not authorization.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldDeliverySource {
    pub actor: Actor,
    pub command: CommandId,
}

/// Durable disposition of an item that was held from automatic delivery.
///
/// `Submitted` records admission of a new command only. It is not proof that a provider or
/// process received or executed that command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", content = "data", rename_all = "snake_case")]
pub enum HeldDeliveryDisposition {
    Held,
    Retired {
        reason: HeldDeliveryRetirementReason,
        actor: Actor,
        command: CommandId,
        at: Timestamp,
    },
    Submitted {
        new_command: CommandId,
        at: Timestamp,
    },
}

/// Durable metadata for a held input. Payload bytes remain in their immutable artifact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldDeliveryRecord {
    pub id: HeldDeliveryId,
    pub project: ProjectId,
    pub seat: SeatId,
    /// Generation of the occupant the original submission targeted, if one existed. This is the
    /// occupant generation observed when the hold was admitted and is immutable thereafter.
    pub original_generation: Option<Generation>,
    pub source: HeldDeliverySource,
    pub payload: ArtifactRef,
    pub reason: HeldDeliveryReason,
    pub created_at: Timestamp,
    pub control_revision: u64,
    pub revision: u64,
    pub disposition: HeldDeliveryDisposition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryGuardState {
    Open,
    Protected,
    Pending,
    Blocked,
    Unknown,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionState {
    Idle,
    Active,
    Stopping,
    Unknown,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuiescenceState {
    Quiescent,
    Pending,
    Blocked,
    Unknown,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatControlReason {
    DeliveryInFlight,
    ExecutionInFlight,
    UncancellableOperation,
    StaleGeneration,
    StoreUnavailable,
    UnsupportedOperation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatControlOutcome {
    Pending,
    Blocked,
    Acquired,
    Released,
}

/// Observed control state. Only desired policy, revision, and held count are Store-owned;
/// effectiveness and execution/quiescence are Runtime observations, not authority grants.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatDeliveryControl {
    pub desired_policy: ViewAvailability<DeliveryPolicy>,
    pub effective_guard: DeliveryGuardState,
    pub execution: ExecutionState,
    pub quiescence: QuiescenceState,
    pub control_revision: ViewAvailability<u64>,
    pub held_delivery_count: ViewAvailability<u64>,
    pub reason: Option<SeatControlReason>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatView {
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: ViewAvailability<Option<PodId>>,
    pub generation: ViewAvailability<Option<Generation>>,
    pub display_name: String,
    pub lifecycle: ViewAvailability<SeatLifecycleState>,
    pub attention: SeatAttention,
    pub current_task: ViewAvailability<Option<SeatTaskSummary>>,
    pub current_run: ViewAvailability<Option<RunId>>,
    pub route_label: ViewAvailability<Option<String>>,
    pub last_activity: LastActivity,
    pub usage: ViewAvailability<SeatUsage>,
    pub delivery: SeatDeliveryControl,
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
    project: ProjectId,
    run: RunId,
    after_sequence: Option<u64>,
    high_water_sequence: u64,
    snapshot_cursor: EventCursor,
}

impl TranscriptCursor {
    #[must_use]
    pub const fn new(
        project: ProjectId,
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
    pub const fn project(self) -> ProjectId {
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

/// Durable transcript reference returned by Store without loading artifact bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptRecord {
    pub run: RunId,
    pub sequence: u64,
    pub artifact: ArtifactRef,
    /// Available on paged transcript reads for showing when the message was committed.
    #[serde(default)]
    pub committed_at: Option<Timestamp>,
}

/// One bounded page of durable transcript artifact references.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptPage {
    pub project: ProjectId,
    pub run: RunId,
    pub snapshot_cursor: EventCursor,
    pub high_water_sequence: Option<u64>,
    pub records: Vec<crate::TranscriptRecord>,
    pub next_cursor: Option<TranscriptCursor>,
}
