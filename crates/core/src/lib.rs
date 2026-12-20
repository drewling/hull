//! No IO, UI, device or provider code.

pub mod away;
pub mod context;
pub mod decision_history;
pub mod events;
pub mod ids;
pub mod json_size;
pub mod mcp;
pub mod messages;
pub mod oauth_callback;
pub mod paths;
pub mod project;
pub mod project_folders;
pub mod routine_commands;
pub mod scope;
pub mod seat_model;
pub mod seat_view;
pub mod seat_working_directory;
pub mod sign_in_page;
pub mod todo;
pub mod usage;
pub mod user_profile;
pub mod work;
pub mod workflows;

#[must_use]
pub fn hull_mcp_server_enabled(path: &std::path::Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|preferences| preferences["hull_mcp_server"] == true)
}

#[cfg(test)]
mod preference_tests {
    #[test]
    fn mcp_access_is_off_for_missing_or_broken_preferences() {
        let path = std::env::temp_dir().join(format!("hull-preferences-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(!super::hull_mcp_server_enabled(&path));
        std::fs::write(&path, b"{").unwrap();
        assert!(!super::hull_mcp_server_enabled(&path));
        std::fs::write(&path, br#"{"hull_mcp_server":true,"other":"kept"}"#).unwrap();
        assert!(super::hull_mcp_server_enabled(&path));
        std::fs::remove_file(path).unwrap();
    }
}

pub use away::{
    AwayBriefing, AwayBriefingInput, AwayBriefingPage, AwayBriefingPageInput, AwayInterval,
    AwayIntervalEnd, AwayPolicy, AwayPolicyEvent, AwayPolicyRevision, BriefingItem, BriefingKind,
    BriefingSeat, PresenceMode, SetPresenceInput,
};
pub use context::{NewRun, RunContext, RunRecord, RunTarget};
pub use decision_history::{
    DecisionActivity, DecisionActivityKind, DecisionHistoryPage, DecisionInboxFilter,
    DecisionInboxPage, DecisionRecord,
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
    ContentBlock, InvalidToolName, Message, MessagePathContext, Role, ToolCall, ToolOutcome,
    ToolResult, ToolSchema,
};
pub use paths::{
    ArtifactRef, ContentHash, InvalidContentHash, InvalidProjectRelativePath, ProjectRelativePath,
    SourceRevision,
};
pub use project::{
    CreateMissionInput, CreatePodInput, CreateSeatInput, CreateSliceInput,
    MAX_SEAT_ROLE_PROMPT_BYTES, PodRecord, ProjectCreationOutcome, ProjectLeadDesignation,
    ProjectLeadProvision, ProjectLeadState, ProjectListItem, ProjectListPage, ProjectMission,
    ProjectMissionSnapshot, ProjectRecord, ProjectRoster, ProjectSeatCursor, ProjectSeatPage,
    ProjectSlice, RenamePodInput, RenameSeatInput, SEAT_ICON_NAMES, SeatRecord, SetSeatPodInput,
    TeamObject,
};
pub use project_folders::{ProjectFolder, ProjectFolders};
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
    AttentionReason, ComposerDraft, ExecutionState, LastActivity, SeatAttention, SeatPod,
    SeatTaskSummary, SeatView, SeatViewPage, SeatViewSnapshot, TranscriptCursor,
    TranscriptFragmentCursor, TranscriptJsonFragment, TranscriptMessageBlock, TranscriptPage,
    TranscriptRecord, ViewError,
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
    USER_PROFILE_MAX_TEXT_BYTES, UserProfileSnapshot,
};
pub use work::{
    ClearedResults, CreateWorkInput, DueWakePage, DueWakeProjectPage, MAX_DUE_WAKE_PAGE_SIZE,
    PROJECT_COMPLETED_WORK_PAGE_SIZE, PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT,
    PendingWorkObligations, ProjectActiveWorkCandidate, ProjectActiveWorkListItem,
    ProjectActiveWorkListPage, ProjectActiveWorkPage, ProjectCompletedWorkItem,
    ProjectCompletedWorkPage, ProjectWorkItem, ProjectWorkPage, TaskState,
    WORK_OUTCOME_EVIDENCE_PAGE_SIZE, WORK_OUTCOME_TEXT_PAGE_BYTES, WakeFailure, WakeIntent,
    WakeState, WakeStopReason, WakeTarget, WorkCancellationRecord, WorkDismissalIdentity,
    WorkDismissalKind, WorkEvidenceArtifactSelection, WorkEvidenceRecord, WorkOutcomeCursor,
    WorkOutcomeKind, WorkOutcomePage, WorkOutcomeRecord, WorkSnapshot,
};
pub use workflows::{
    AnswerDecisionInput, AnswerOrigin, BlockedWorkContext, BlockedWorkItem, CreateDecisionInput,
    DecisionAnswer, DecisionConstraint, DecisionError, DecisionOption, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionScope, DecisionSource, DecisionState, DecisionUrgency, DecisionValue,
    MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition,
    OccurrenceError, OccurrenceFailureReason, OccurrenceKey, OccurrenceResolution,
    OccurrenceResolutionError, OccurrenceTiming, PausedRange, PinnedProposal, PinnedRoutineWork,
    Recurrence, ReviewLink, RoutineDefinition, RoutineError, RoutineRevision, ValidatedZone,
};
