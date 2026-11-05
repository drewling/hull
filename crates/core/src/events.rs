use crate::{
    ArtifactRef, AttemptId, AwayPolicyEvent, CommandId, ControlHolderId, DecisionAnswer,
    DecisionId, DecisionRequest, DeliveryPolicy, EffectId, EventCursor, EventId, Generation,
    HeldDeliveryId, HeldDeliveryRecord, HeldDeliveryRetirementReason, ProjectId,
    ProjectRelativePath, QueueItemId, RoutineDefinition, RoutineId, RoutineRevision, RunId, Scope,
    SeatId, TaskId, Timestamp, TodoPlan, ToolActivityCategory, ToolCallId,
    ToolCallNoDispatchOutcome, UserModelChange, UserModelId,
};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub id: EventId,
    pub cursor: EventCursor,
    pub schema_version: u32,
    pub scope: JournalScope,
    pub aggregate: AggregateId,
    pub aggregate_version: u64,
    pub correlation: CommandId,
    pub causation: Option<EventId>,
    pub actor: Actor,
    pub occurred_at: Timestamp,
    pub event: DomainEvent,
}

/// Scope of an event in the one durable journal.
///
/// Project values retain the legacy bare [`Scope`] JSON representation. Owner-global values use
/// the explicit `{"kind":"owner_global"}` marker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JournalScope {
    Project(Scope),
    Host,
    OwnerGlobal,
}

impl JournalScope {
    #[must_use]
    pub const fn project_scope(&self) -> Option<&Scope> {
        match self {
            Self::Project(scope) => Some(scope),
            Self::Host | Self::OwnerGlobal => None,
        }
    }

    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        match self {
            Self::Project(scope) => Some(scope.project()),
            Self::Host | Self::OwnerGlobal => None,
        }
    }
}

impl From<Scope> for JournalScope {
    fn from(scope: Scope) -> Self {
        Self::Project(scope)
    }
}

impl Serialize for JournalScope {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Project(scope) => scope.serialize(serializer),
            Self::OwnerGlobal => {
                use serde::ser::SerializeStruct;

                let mut marker = serializer.serialize_struct("JournalScope", 1)?;
                marker.serialize_field("kind", "owner_global")?;
                marker.end()
            }
            Self::Host => {
                use serde::ser::SerializeStruct;

                let mut marker = serializer.serialize_struct("JournalScope", 1)?;
                marker.serialize_field("kind", "host")?;
                marker.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for JournalScope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ScopeValue(serde_json::Value);

        impl<'de> Deserialize<'de> for ScopeValue {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                struct ScopeValueVisitor;

                impl<'de> Visitor<'de> for ScopeValueVisitor {
                    type Value = serde_json::Value;

                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str("a journal scope object")
                    }

                    fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
                    where
                        A: MapAccess<'de>,
                    {
                        let mut object = serde_json::Map::new();
                        while let Some((key, value)) =
                            access.next_entry::<String, serde_json::Value>()?
                        {
                            if object.contains_key(&key) {
                                return Err(serde::de::Error::custom(
                                    "duplicate journal scope field",
                                ));
                            }
                            object.insert(key, value);
                        }
                        Ok(serde_json::Value::Object(object))
                    }
                }

                deserializer.deserialize_map(ScopeValueVisitor).map(Self)
            }
        }

        let value = ScopeValue::deserialize(deserializer)?.0;
        if let Some(object) = value.as_object()
            && object.contains_key("kind")
        {
            if object.len() == 1
                && object.get("kind").and_then(serde_json::Value::as_str) == Some("owner_global")
            {
                return Ok(Self::OwnerGlobal);
            }
            if object.len() == 1
                && object.get("kind").and_then(serde_json::Value::as_str) == Some("host")
            {
                return Ok(Self::Host);
            }
            return Err(serde::de::Error::custom(
                "malformed or ambiguous journal scope marker",
            ));
        }
        Scope::deserialize(value)
            .map(Self::Project)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AggregateId {
    Project(crate::ProjectId),
    Mission(crate::MissionId),
    Slice(crate::SliceId),
    Rig(crate::RigId),
    Seat(crate::SeatId),
    SeatTodoPlan(SeatId),
    Pod(crate::PodId),
    Task(crate::TaskId),
    SeatDeliveryControl(SeatId),
    QueueItem(crate::QueueItemId),
    Run(RunId),
    Attempt(AttemptId),
    Effect(EffectId),
    HeldDelivery(HeldDeliveryId),
    Decision(DecisionId),
    Routine(RoutineId),
    AwayPolicy,
    UserModel(UserModelId),
}

/// Bounded reason why a previously admitted context checkpoint is no longer trusted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointInvalidationReason {
    ArtifactMissing,
    UnsafeArtifact,
    ContentMismatch,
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
    /// Run that invoked this decision, when created through the run-bound tool path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_run: Option<crate::RunId>,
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
        #[serde(default)]
        root: Option<PathBuf>,
    },
    PortableProjectDefinitionImported {
        source_hash: crate::ContentHash,
    },
    ProjectRenamed {
        name: String,
    },
    ProjectLeadDesignated {
        seat: SeatId,
    },
    ProjectLeadTransferred {
        from: SeatId,
        to: SeatId,
    },
    ProjectLeadRevoked {
        seat: SeatId,
    },
    ProjectArchived {
        archived_at: Option<Timestamp>,
    },
    ProjectReordered {
        before: Option<ProjectId>,
    },
    SeatCreated {
        seat: crate::SeatId,
        name: String,
        #[serde(default)]
        role: String,
    },
    PodCreated {
        pod: crate::PodId,
        name: String,
    },
    PodRenamed {
        pod: crate::PodId,
        name: String,
    },
    SeatPodChanged {
        seat: SeatId,
        pod: Option<crate::PodId>,
    },
    SeatModelSelectionChanged {
        seat: SeatId,
        revision: u64,
        current: crate::SeatModelTarget,
        pending: Option<crate::SeatModelTarget>,
        outcome: crate::SeatModelSelectionOutcome,
    },
    SeatWorkingDirectoryChanged {
        seat: SeatId,
        revision: u64,
        path: Option<ProjectRelativePath>,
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
        #[serde(default)]
        goal: Option<String>,
        #[serde(default)]
        done_condition: Option<String>,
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
    WorkExecutionInputPinned {
        task: crate::TaskId,
        revision: u64,
        artifact: ArtifactRef,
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
    WorkOutcomeDeclared {
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        revision: u64,
        result: String,
        evidence: Vec<ArtifactRef>,
    },
    WorkCancellationDeclared {
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        revision: u64,
        reason: String,
        evidence: Vec<ArtifactRef>,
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
        #[serde(default)]
        context: Option<crate::WorkHandoffContext>,
    },
    OwnershipGenerationChanged {
        seat: crate::SeatId,
        generation: crate::Generation,
    },
    RunTransitioned {
        run: RunId,
        state: RunState,
    },
    RunStopRecorded {
        run: RunId,
        attempt: AttemptId,
        reason: RunStopReason,
    },
    AttemptTransitioned {
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_detail: Option<String>,
    },
    ProviderInvocationMayHaveDispatched {
        run: RunId,
        attempt: AttemptId,
    },
    EffectIntent {
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: String,
        arguments_hash: crate::ContentHash,
    },
    ToolCallNotDispatched {
        run: RunId,
        attempt: AttemptId,
        call: ToolCallId,
        category: ToolActivityCategory,
        outcome: ToolCallNoDispatchOutcome,
    },
    EffectDispatchAdmitted {
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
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
    ContextCheckpointInvalidated {
        revision: u64,
        reason: CheckpointInvalidationReason,
    },
    ContextCheckpointAutomaticallyAdmitted {
        revision: u64,
        checkpoint_hash: crate::ContentHash,
        parent_hash: Option<crate::ContentHash>,
        source_run: RunId,
        source_attempt: AttemptId,
    },
    ContextCheckpointManuallyAdmitted {
        revision: u64,
        checkpoint_hash: crate::ContentHash,
        parent_hash: Option<crate::ContentHash>,
        source_run: RunId,
        source_attempt: AttemptId,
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
    FileWriteBatchIntent {
        batch: CommandId,
        member: CommandId,
        path: ProjectRelativePath,
        expected_hash: Option<crate::ContentHash>,
        new_hash: Option<crate::ContentHash>,
    },
    FileWriteBatchSettled {
        batch: CommandId,
        outcome: FileWriteBatchOutcome,
        members: Vec<FileWriteBatchMemberOutcome>,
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
    RoutineCreated {
        definition: RoutineDefinition,
    },
    RoutineRevisionCreated {
        definition: RoutineDefinition,
    },
    RoutinePaused {
        routine: RoutineId,
        revision: RoutineRevision,
        paused_at: Timestamp,
    },
    RoutineResumed {
        routine: RoutineId,
        revision: RoutineRevision,
        resumed_at: Timestamp,
    },
    RoutineDeleted {
        routine: RoutineId,
        revision: RoutineRevision,
        deleted_at: Timestamp,
    },
    AwayPolicyChanged {
        change: AwayPolicyEvent,
    },
    UserModelChanged {
        change: UserModelChange,
    },
    SeatTodoPlanReplaced {
        plan: TodoPlan,
    },
}

/// Why a Runtime deliberately stopped an otherwise active generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStopReason {
    MaxTurns,
    LoopDetected,
    Budget,
}

fn initial_usage_revision() -> u32 {
    1
}

#[cfg(test)]
mod journal_scope_tests {
    use super::{AggregateId, DomainEvent, JournalScope};
    use crate::{
        Actor, CommandId, EvidenceCursor, ModelScope, ModelStateRevision, ProjectId, Scope,
        Timestamp, UserModelChange, UserModelEvent, UserModelId,
    };

    #[test]
    fn project_scope_keeps_the_legacy_bare_json_shape() {
        let scope = Scope::new(ProjectId::new(), None, None).unwrap();
        let legacy_json = serde_json::to_string(&scope).unwrap();
        let encoded_scope = serde_json::to_string(&JournalScope::Project(scope)).unwrap();

        assert_eq!(encoded_scope, legacy_json);
        assert_eq!(
            serde_json::from_str::<JournalScope>(&legacy_json).unwrap(),
            JournalScope::Project(scope)
        );
    }

    #[test]
    fn owner_global_scope_uses_only_its_explicit_marker() {
        let scope = JournalScope::OwnerGlobal;

        assert_eq!(
            serde_json::to_string(&scope).unwrap(),
            r#"{"kind":"owner_global"}"#
        );
        assert_eq!(
            serde_json::from_str::<JournalScope>(r#"{"kind":"owner_global"}"#).unwrap(),
            scope
        );
        for malformed in [
            r#"{"kind":"project"}"#,
            r#"{"kind":"owner_global","project":"p"}"#,
            r#"{"kind":"owner_global","kind":"owner_global"}"#,
        ] {
            assert!(serde_json::from_str::<JournalScope>(malformed).is_err());
        }
    }

    #[test]
    fn host_journal_scope_uses_a_distinct_explicit_marker() {
        assert_eq!(
            serde_json::to_string(&JournalScope::Host).unwrap(),
            r#"{"kind":"host"}"#
        );
        assert_eq!(
            serde_json::from_str::<JournalScope>(r#"{"kind":"host"}"#).unwrap(),
            JournalScope::Host
        );
        assert_eq!(JournalScope::Host.project(), None);
    }

    #[test]
    fn user_model_change_is_a_typed_owner_global_journal_event() {
        let model = UserModelId::new();
        let change = UserModelChange {
            command: CommandId::new(),
            actor: Actor::User,
            scope: ModelScope::OwnerGlobal,
            state_revision: ModelStateRevision::new(1),
            occurred_at: Timestamp::now(),
            event: UserModelEvent::EvidenceRecorded {
                episode: crate::EvidenceEpisodeId::new(),
                source: crate::ModelSourceId::new(),
                cursor: EvidenceCursor::new(1),
            },
        };
        let event = DomainEvent::UserModelChanged {
            change: change.clone(),
        };
        let encoded = serde_json::to_vec(&event).unwrap();
        let decoded: DomainEvent = serde_json::from_slice(&encoded).unwrap();

        assert_eq!(decoded, event);
        let aggregate = AggregateId::UserModel(model);
        assert_eq!(
            serde_json::from_slice::<AggregateId>(&serde_json::to_vec(&aggregate).unwrap())
                .unwrap(),
            aggregate
        );
        assert_eq!(JournalScope::OwnerGlobal.project(), None);
    }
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
pub enum FileWriteBatchOutcome {
    Installed,
    RolledBack,
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileWriteBatchMemberOutcome {
    pub command: CommandId,
    pub path: ProjectRelativePath,
    pub new_hash: Option<crate::ContentHash>,
    pub observed_hash: Option<crate::ContentHash>,
    pub conflict_reason: Option<FileWriteConflictReason>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileWriteConflictReason {
    TargetChanged,
    PostInstallHashMismatch,
    ProjectRootChanged,
    SourceRevisionChanged,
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
