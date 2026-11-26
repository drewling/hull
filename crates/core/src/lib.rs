//! No IO, UI, device or provider code.

pub mod away;
pub mod context;
pub mod decision_history;
pub mod events;
pub mod ids;
pub mod json_size;
pub mod mcp;
pub mod messages;
pub mod paths;
pub mod project;
pub mod routine_commands;
pub mod scope;
pub mod seat_model;
pub mod seat_view;
pub mod seat_working_directory;
pub mod todo;
pub mod usage;
pub mod user_profile;
pub mod voice;
pub mod work;
pub mod workflows;

pub use away::{
    AwayBriefing, AwayBriefingInput, AwayBriefingPage, AwayBriefingPageInput, AwayInterval,
    AwayIntervalEnd, AwayPolicy, AwayPolicyEvent, AwayPolicyRevision, BriefingItem, BriefingKind,
    BriefingSeat, PresenceMode, SetPresenceInput,
};
pub use context::{NewRun, RunContext, RunRecord, RunTarget};
pub use decision_history::{
    DecisionActivity, DecisionActivityKind, DecisionHistoryPage, DecisionInboxFilter,
    DecisionInboxPage, DecisionOverride, DecisionRecord,
};
pub use events::{
    Actor, AwayTriage, AwayTriageExpectation, AwayTriageRetry, DecisionBlockerPin,
    DecisionSnapshot, RunState,
};
pub use ids::{
    AttemptId, AwayIntervalId, CommandId, DecisionId, DecisionOptionId, EventId,
    InvalidProviderCallId, InvalidRevision, MessageId, MissionId, OccurrenceId, PodId, ProjectId,
    ProviderCallId, RoutineId, RunId, SeatId, SliceId, TaskId, Timestamp, TodoItemId, ToolCallId,
    WakeId,
};
pub use mcp::McpCall;
pub use messages::{
    ContentBlock, InvalidToolName, Message, Role, ToolCall, ToolOutcome, ToolResult, ToolSchema,
};
pub use paths::{
    ArtifactIntegrityCommitment, ArtifactRef, ContentHash, InvalidContentHash,
    InvalidProjectRelativePath, ProjectRelativePath, SourceRevision,
};
pub use project::{
    CreateMissionInput, CreatePodInput, CreateSeatInput, CreateSliceInput,
    MAX_SEAT_ROLE_PROMPT_BYTES, PodRecord, ProjectCreationOutcome, ProjectLeadDesignation,
    ProjectLeadProvision, ProjectLeadState, ProjectListItem, ProjectListPage, ProjectMission,
    ProjectMissionSnapshot, ProjectRecord, ProjectRoster, ProjectSeatCursor, ProjectSeatPage,
    ProjectSlice, RenamePodInput, RenameSeatInput, SEAT_ICON_NAMES, SeatRecord, SetSeatPodInput,
};
pub use routine_commands::{
    AdmitScheduledOccurrenceInput, CreateRoutineInput, DeleteOwnRoutineInput, DeleteRoutineInput,
    EditRoutineInput, RoutineLastRun, RoutineLastRunState, RoutineListItem, RoutineListPage,
    RoutineSchedulerPage, SetRoutinePausedInput,
};
pub use scope::{Scope, ScopeError};
pub use seat_model::{
    InvalidSeatModelRoute, MAX_SEAT_MODEL_ROUTE_ID_BYTES, SeatModelRoute, SeatModelSelection,
};
pub use seat_view::{
    AttentionReason, ExecutionState, LastActivity, SeatAttention, SeatTaskSummary, SeatTurnLimit,
    SeatView, SeatViewSnapshot, TranscriptCursor, TranscriptFragmentCursor, TranscriptJsonFragment,
    TranscriptPage, TranscriptRecord, ViewError,
};
pub use seat_working_directory::SeatWorkingDirectory;
pub use todo::{
    ReplaceSeatTodoPlanInput, TODO_PLAN_PAGE_SIZE, TodoItem, TodoPlan, TodoPlanContent,
    TodoPlanCursor, TodoPlanError, TodoPlanPage, TodoStatus,
};
pub use usage::{
    CacheWriteDetails, CostAmount, CurrencyCode, InvalidCurrencyCode, ResponseUsage, TokenUsage,
    UsageBy, UsageSubject, UsageTotals,
};
pub use user_profile::{
    ProfileEvidence, ProfileEvidenceSource, USER_PROFILE_MAX_BYTES, USER_PROFILE_MAX_EVIDENCE,
    UserProfileSnapshot,
};
pub use voice::{InvalidTranscriptText, TranscriptText};
pub use work::{
    CreateProjectLeadWorkInput, CreateWorkInput, DueWakePage, MAX_DUE_WAKE_PAGE_SIZE,
    PROJECT_COMPLETED_WORK_PAGE_SIZE, PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT,
    PendingWorkObligations, ProjectActiveWorkCandidate, ProjectActiveWorkListItem,
    ProjectActiveWorkListPage, ProjectActiveWorkPage, ProjectCompletedWorkItem,
    ProjectTaskTitleCursor, ProjectTaskTitlePage, ProjectWorkItem, ProjectWorkPage, TaskState,
    WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES, WORK_OUTCOME_EVIDENCE_PAGE_SIZE,
    WORK_OUTCOME_TEXT_PAGE_BYTES, WakeFailure, WakeIntent, WakeState, WakeStopReason, WakeTarget,
    WorkCancellationRecord, WorkEvidenceArtifactCursor, WorkEvidenceArtifactPage,
    WorkEvidenceArtifactRead, WorkEvidenceArtifactSelection, WorkEvidenceArtifactUnavailableReason,
    WorkEvidenceRecord, WorkOutcomeCursor, WorkOutcomeKind, WorkOutcomePage, WorkOutcomeRecord,
    WorkSnapshot,
};
pub use workflows::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, AnswerOrigin, BlockedWorkContext,
    BlockedWorkItem, CreateDecisionInput, DecisionAnswer, DecisionConstraint, DecisionError,
    DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionResponsePayload, DecisionRevision, DecisionRouteHop,
    DecisionScope, DecisionSource, DecisionState, DecisionUrgency, DecisionValue, HoldReason,
    MissedRunPolicy, NextDue, NominalRange, NominalScheduledOccurrenceKey, Occurrence,
    OccurrenceDisposition, OccurrenceError, OccurrenceFailureReason, OccurrenceKey,
    OccurrenceResolution, OccurrenceResolutionError, OccurrenceTiming, PausedRange, PinnedProposal,
    PinnedRoutineWork, Recurrence, ReviewLink, RoutineDefinition, RoutineError, RoutineRevision,
    SkipReason, ValidatedZone, WorkExecutionInputPin, WorkExecutionInputV1,
};
