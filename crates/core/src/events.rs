use crate::{
    ArtifactRef, AttemptId, AwayPolicyEvent, CommandId, DecisionAnswer, DecisionId,
    DecisionRequest, EventCursor, EventId, Message, ProjectId, ProjectRelativePath, QueueItemId,
    RoutineDefinition, RoutineId, RoutineRevision, RunId, Scope, SeatId, TaskId, Timestamp,
    TodoPlan, UserModelChange, UserModelId,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
/// Each journal scope uses an explicit kind marker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AggregateId {
    Project(crate::ProjectId),
    Mission(crate::MissionId),
    Slice(crate::SliceId),
    Seat(crate::SeatId),
    SeatTodoPlan(SeatId),
    Pod(crate::PodId),
    Task(crate::TaskId),
    QueueItem(crate::QueueItemId),
    Run(RunId),
    Decision(DecisionId),
    Routine(RoutineId),
    AwayPolicy,
    UserModel(UserModelId),
}

/// Immutable work version captured when a decision asks to resolve a blocker.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionBlockerPin {
    pub task: TaskId,
    pub item: QueueItemId,
    pub queue_version: u64,
    pub owner: SeatId,
}

/// Full immutable decision projection persisted in each decision event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionSnapshot {
    pub request: DecisionRequest,
    pub blocker_pin: Option<DecisionBlockerPin>,
    /// Run that invoked this decision, when created through the run-bound tool path.
    #[serde(skip_serializing_if = "Option::is_none")]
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
        root: PathBuf,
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
        role: String,
    },
    SeatRenamed {
        seat: crate::SeatId,
        name: String,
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
    TaskCreated {
        task: crate::TaskId,
        title: String,
    },
    MissionCreated {
        mission: crate::MissionId,
        name: String,
        goal: Option<String>,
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
    },
    QueueItemClosed {
        task: TaskId,
        item: QueueItemId,
        reason: QueueItemCloseReason,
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
    TranscriptCommitted {
        run: RunId,
        message: Message,
        sequence: u64,
    },
    WakeRequested {
        wake: crate::WakeId,
        task: crate::TaskId,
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
    /// Retained to deserialize historical run-stop events; current runtime does not emit this reason.
    LoopDetected,
}

#[cfg(test)]
mod journal_scope_tests {
    use super::{AggregateId, DomainEvent, JournalScope};
    use crate::{
        Actor, CommandId, EvidenceCursor, ModelScope, ModelStateRevision, ProjectId, Scope,
        Timestamp, UserModelChange, UserModelEvent, UserModelId,
    };

    #[test]
    fn project_scope_uses_an_explicit_kind_marker() {
        let scope = Scope::new(ProjectId::new(), None, None).unwrap();
        let encoded_scope = serde_json::to_string(&JournalScope::Project(scope)).unwrap();
        assert!(encoded_scope.starts_with(r#"{"kind":"project","id":{"project""#));
        assert_eq!(
            serde_json::from_str::<JournalScope>(&encoded_scope).unwrap(),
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
pub enum QueueItemCloseReason {
    Completed,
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
}
