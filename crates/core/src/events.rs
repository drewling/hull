use crate::{
    ArtifactRef, AttemptId, CommandId, ControlHolderId, DecisionAnswer, DecisionId,
    DecisionRequest, DeliveryPolicy, EffectId, EventCursor, EventId, Generation, HeldDeliveryId,
    HeldDeliveryRecord, HeldDeliveryRetirementReason, ProjectRelativePath, QueueItemId, RunId,
    Scope, SeatId, TaskId, Timestamp, ToolCallId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub id: EventId,
    pub cursor: EventCursor,
    pub schema_version: u32,
    pub scope: Scope,
    pub aggregate: AggregateId,
    pub aggregate_version: u64,
    pub correlation: CommandId,
    pub causation: Option<EventId>,
    pub actor: Actor,
    pub occurred_at: Timestamp,
    pub event: DomainEvent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AggregateId {
    Project(crate::ProjectId),
    Mission(crate::MissionId),
    Slice(crate::SliceId),
    Rig(crate::RigId),
    Seat(crate::SeatId),
    Pod(crate::PodId),
    Task(crate::TaskId),
    SeatDeliveryControl(SeatId),
    QueueItem(crate::QueueItemId),
    Run(RunId),
    Attempt(AttemptId),
    Effect(EffectId),
    HeldDelivery(HeldDeliveryId),
    Decision(DecisionId),
}

/// Immutable work/control versions captured when a decision asks to resolve a blocker.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionBlockerPin {
    pub task: TaskId,
    pub item: QueueItemId,
    pub queue_version: u64,
    pub owner: SeatId,
    pub owner_generation: Option<Generation>,
    /// `None` means no persisted human-control row existed at request creation.
    pub control_revision: Option<u64>,
}

/// Full immutable decision projection persisted in each decision event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionSnapshot {
    pub request: DecisionRequest,
    pub blocker_pin: Option<DecisionBlockerPin>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Actor {
    System,
    User,
    Seat(crate::SeatId),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum DomainEvent {
    ProjectCreated {
        name: String,
    },
    SeatCreated {
        seat: crate::SeatId,
        name: String,
        #[serde(default)]
        role: String,
    },
    SeatDeliveryPolicyChanged {
        seat: SeatId,
        policy: DeliveryPolicy,
        control_revision: u64,
    },
    SeatControlChanged {
        seat: SeatId,
        request: CommandId,
        expected_generation: Option<crate::Generation>,
        control_revision: u64,
        holder: Option<ControlHolderId>,
        outcome: crate::SeatControlOutcome,
        reason: Option<crate::SeatControlReason>,
    },
    HeldDeliveryRecorded {
        record: HeldDeliveryRecord,
    },
    HeldDeliveryRetired {
        delivery: HeldDeliveryId,
        record_revision: u64,
        reason: HeldDeliveryRetirementReason,
    },
    HeldDeliverySubmitted {
        delivery: HeldDeliveryId,
        record_revision: u64,
        command: CommandId,
    },
    TaskCreated {
        task: crate::TaskId,
        title: String,
    },
    MissionCreated {
        mission: crate::MissionId,
        name: String,
    },
    SliceCreated {
        mission: crate::MissionId,
        slice: crate::SliceId,
        name: String,
    },
    WorkIntentRecorded {
        task: crate::TaskId,
        outcome: String,
        done_condition: String,
        source_revision: Option<crate::SourceRevision>,
    },
    ObligationBlocked {
        task: crate::TaskId,
        item: crate::QueueItemId,
        reason: String,
    },
    ObligationUnblocked {
        task: crate::TaskId,
        item: crate::QueueItemId,
    },
    WorkEvidenceAttached {
        task: crate::TaskId,
        item: crate::QueueItemId,
        artifact: crate::ArtifactRef,
    },
    WorkAccepted {
        task: crate::TaskId,
        revision: u64,
        evidence: Vec<crate::ArtifactRef>,
    },
    QueueItemCreated {
        task: TaskId,
        item: QueueItemId,
        owner: SeatId,
        predecessor: Option<QueueItemId>,
    },
    QueueItemClosed {
        task: TaskId,
        item: QueueItemId,
        reason: QueueItemCloseReason,
        successor: Option<QueueItemId>,
    },
    QueueItemHandedOff {
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
    },
    OwnershipGenerationChanged {
        seat: crate::SeatId,
        generation: crate::Generation,
    },
    RunTransitioned {
        run: RunId,
        state: RunState,
    },
    AttemptTransitioned {
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
    },
    EffectIntent {
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: String,
        arguments_hash: crate::ContentHash,
    },
    EffectSettled {
        effect: EffectId,
        outcome: crate::ToolOutcome,
    },
    TranscriptCommitted {
        run: RunId,
        artifact: ArtifactRef,
        sequence: u64,
    },
    UsageRecorded {
        usage: crate::UsageRecord,
        #[serde(default = "initial_usage_revision")]
        revision: u32,
    },
    DormancyChanged {
        dormant: bool,
    },
    WakeRequested {
        wake: crate::WakeId,
        task: crate::TaskId,
    },
    FileWriteIntent {
        path: ProjectRelativePath,
        expected_hash: Option<crate::ContentHash>,
        new_hash: crate::ContentHash,
    },
    FileWriteSettled {
        command: CommandId,
        project: crate::ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        new_hash: crate::ContentHash,
        status: FileWriteStatus,
        observed_hash: Option<crate::ContentHash>,
        conflict_reason: Option<FileWriteConflictReason>,
    },
    DecisionCreated {
        snapshot: DecisionSnapshot,
    },
    DecisionRouteAdvanced {
        snapshot: DecisionSnapshot,
        from: Actor,
        to: Actor,
        user_override_reason: Option<String>,
    },
    DecisionAnswered {
        snapshot: Box<DecisionSnapshot>,
        answer: DecisionAnswer,
    },
    DecisionCancelled {
        snapshot: DecisionSnapshot,
        reason: String,
    },
}

fn initial_usage_revision() -> u32 {
    1
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileWriteStatus {
    Installed,
    Conflict,
    MissingStage,
    CorruptStage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileWriteConflictReason {
    TargetChanged,
    PostInstallHashMismatch,
    ProjectRootChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueItemCloseReason {
    Completed,
    HandedOff,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}
