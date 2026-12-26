pub use chat_history_search::{
    ChatHistoryCandidate, ChatHistoryPosition, ChatHistorySource, RecentRun, RunScope,
};
pub use file_replace::{ProjectFileWriteError, replace_in_directory};
pub use hull_core::ComposerDraft;
pub use hull_core::DecisionSnapshot;
pub use hull_core::RunRecord;
pub use hull_core::SeatWorkingDirectory;
pub use hull_core::TranscriptRecord;
use hull_core::{
    Actor, ArtifactRef, AttemptId, ContentHash, Message, MissionId, ProjectId, ProjectRelativePath,
    RunContext, RunId, RunState, Scope, SeatId, SeatModelRoute, SeatModelSelection, SliceId,
    SourceRevision, TaskId, Timestamp, WakeId,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
pub use seat_context::ChatHistory;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use thiserror::Error;

mod away;
mod briefing;
mod chat_history_search;
mod chat_reset;
mod composer_drafts;
mod cursor_signing;
mod decision;
mod file_replace;
mod generation_admission;
mod pending_messages;
mod persistence;
mod portable_instruction_update;
mod project_active_work;
mod project_completed_work;
mod project_definition;
mod project_folders;
mod project_lead;
mod project_paths;
mod project_reads;
mod project_tree;
mod project_work;
mod restart_interrupt;
mod routine;
mod runs;
mod seat_context;
mod seat_model;
mod seat_view;
mod seat_working_directory;
mod team_composition;
mod team_definition;
mod todo;
mod transcript;
mod unread;
mod usage;
pub use usage::ContextReading;
mod user_profile;
mod wake_commands;
mod wake_queries;
mod work_activity;
mod work_creation;
mod work_dismissals;
mod work_lifecycle;
mod work_outcome;
mod work_snapshot;
mod work_validation;
pub use decision::{
    AwayTriageClaim, CreateDecisionForRunInput, DecisionHistoryPage, DecisionReadScope,
    DecisionRecord, WithdrawnQuestion,
};
pub use generation_admission::GenerateAdmissionOptions;
pub use hull_core::MAX_DUE_WAKE_PAGE_SIZE;
pub use hull_core::NewRun;
pub use hull_core::PROJECT_COMPLETED_WORK_PAGE_SIZE;
pub use hull_core::ProjectLeadProvision;
pub use hull_core::WorkDismissalKind;
pub use hull_core::{AnswerDecisionInput, CreateDecisionInput, ReplaceSeatTodoPlanInput};
use hull_core::{
    CreateWorkInput, TaskState, WorkCancellationRecord, WorkEvidenceRecord, WorkSnapshot,
};
pub use hull_core::{DueWakePage, DueWakeProjectPage, WakeIntent, WakeState};
/// Complete project-scoped Active-work candidates and their durable read cursor.
pub use pending_messages::{PendingMessage, RunOutcome, RunWorkCompletion, TurnRequest};
pub use persistence::PersistenceError;
pub use portable_instruction_update::ReplaceLeadSeatInstruction;
pub use project_active_work::ProjectToolActiveWorkPage;
pub use project_definition::{
    ImportProjectDefinition, ImportProjectDefinitionMission, ImportProjectDefinitionPod,
    ImportProjectDefinitionSeat, ImportProjectDefinitionSlice, ProjectDefinitionImportOutcome,
};
pub use project_paths::validate_project_root;
use project_work::MAX_PROJECT_ROSTER_LIMIT;
pub(crate) use runs::{
    RUN_COLUMNS, load_run, parse_run, raw_run, validate_run_attempt_owner, validate_run_owner,
};
pub use seat_view::active_work::{ActiveWorkSeat, ActiveWorkSeatSnapshot};
pub use seat_view::{
    EnsureNativeSeatInput, SeatTranscriptRunSource, TaskReplies, TaskResultCursor, TaskResultPage,
    TaskResultPageRequest,
};
use seat_view::{timestamp_text, validate_project_seat};
pub use seat_working_directory::SetSeatWorkingDirectoryForRunInput;
pub use team_definition::{
    ProjectTeamDefinition, ProjectTeamDefinitionSnapshot, ProjectTeamDefinitionSyncOutcome,
    ProjectTeamMission, ProjectTeamPod, ProjectTeamSeat, ProjectTeamSlice,
};
pub use wake_commands::{WakeFailure, WakeStopReason};
pub(crate) use wake_commands::{parse_wake_failure, parse_wake_stop_reason};
pub use work_creation::CreateTaskWithInput;
pub use work_snapshot::MAX_WORK_EVIDENCE_BYTES;
pub(crate) use work_validation::{
    increment_work_revision, parse_task_state, validate_evidence_obligation,
    validate_scope_parents, validate_seat_membership, validate_work_not_cancelled, work_scope,
};

const SQLITE_MIN_VERSION: i32 = 3_051_003;
const MAX_PROJECT_LIST_LIMIT: usize = 500;
/// Schema version of the frozen beta baseline, `baseline_schema.sql`. Databases below it are
/// moved aside; databases at or above it are upgraded by `persistence::MIGRATIONS`.
const BASELINE_SCHEMA_VERSION: i64 = 113;
/// Current SQLite schema version: the baseline plus one per migration. The release workflow
/// reads this literal, and a test checks it against `persistence::MIGRATIONS`.
pub const CURRENT_SCHEMA_VERSION: i64 = 137;
/// SQLite `application_id` stamped on every Hull database ("HULL" in ASCII).
const HULL_APPLICATION_ID: i64 = 0x4855_4C4C;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const COORDINATOR_LOCK_WAIT: Duration = Duration::from_millis(500);
const COORDINATOR_LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Open(StoreOpenError),
    #[error(transparent)]
    Persistence(PersistenceError),
    #[error("{}", .0.message())]
    Command(CommandErrorKind),
    #[error("{}", .0.message())]
    Project(ProjectErrorKind),
    #[error("{}", .0.message())]
    Team(TeamErrorKind),
    #[error("{}", .0.message())]
    Work(WorkErrorKind),
    #[error("{}", .0.message())]
    Read(ReadErrorKind),
    #[error("{}", .0.message())]
    AwayBriefing(AwayBriefingErrorKind),
    #[error("{context}")]
    Caused {
        context: Box<StoreError>,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    #[error("{}", .0.message())]
    Run(RunErrorKind),
    #[error("{}", .0.message())]
    Decision(DecisionErrorKind),
    #[error("{}", .0.message())]
    Routine(RoutineErrorKind),
    #[error("{}", .0.message())]
    Todo(TodoErrorKind),
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct PoisonedStoreMutex(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandErrorKind {
    PayloadConflict,
    RevisionConflict,
    Conflict(&'static str),
}

impl CommandErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::PayloadConflict => "command ID was previously used with a different payload",
            Self::RevisionConflict => {
                "stored revision does not match the caller's expected revision"
            }
            Self::Conflict(message) => message,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadErrorKind {
    InvalidCursor,
    CursorSigningUnavailable,
    TranscriptGap,
    LimitExceeded,
}

impl ReadErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidCursor => "cursor is invalid for the requested read",
            Self::CursorSigningUnavailable => "cursor signing is unavailable",
            Self::TranscriptGap => {
                "transcript sequence contains a gap within the requested snapshot"
            }
            Self::LimitExceeded => "snapshot or event query exceeded the configured limit",
        }
    }
}

#[derive(Debug)]
pub enum StoreOpenError {
    CoordinatorAlreadyRunning,
    DataReset {
        backup: String,
        source: Box<StoreError>,
    },
    SqliteTooOld {
        found: String,
    },
    /// The data was written by a newer Hull. It is left untouched.
    NewerData {
        found: i64,
    },
}

impl std::fmt::Display for StoreOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CoordinatorAlreadyRunning => f.write_str(
                "This Hull data folder is already in use. Close the other Hull window or choose another data folder.",
            ),
            Self::DataReset { backup, source } => {
                write!(
                    f,
                    "Hull moved old data to {backup} before opening failed: {source}"
                )
            }
            Self::SqliteTooOld { .. } => f.write_str(
                "Hull needs a newer local database library. Update Hull, then try again.",
            ),
            Self::NewerData { found } => write!(
                f,
                "This data was saved by a newer version of Hull (database version {found}). Update Hull to open it; nothing was changed."
            ),
        }
    }
}

impl std::error::Error for StoreOpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DataReset { source, .. } => Some(source.as_ref()),
            Self::CoordinatorAlreadyRunning
            | Self::SqliteTooOld { .. }
            | Self::NewerData { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunErrorKind {
    NotFound,
    InvalidTransition,
    WakeNotEligible,
    OwnerBusy,
}

impl RunErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::NotFound => "run does not exist",
            Self::InvalidTransition => {
                "run or attempt is not in a state that permits this operation"
            }
            Self::WakeNotEligible => "wake intent does not exist or is not eligible",
            Self::OwnerBusy => "seat already has an active owner",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionErrorKind {
    InvalidState,
    NotFound,
    AlreadyExists,
    NotAuthorized,
    BlockerChanged,
    InvalidPayload,
}

impl DecisionErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidState => "decision request is invalid for initial persistence",
            Self::NotFound => "decision does not exist in the authorized project scope",
            Self::AlreadyExists => "decision ID already exists",
            Self::NotAuthorized => "decision route or answer actor is not authorized",
            Self::BlockerChanged => "decision blocker pin is stale",
            Self::InvalidPayload => "decision payload is invalid",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwayBriefingErrorKind {
    IntervalNotFound,
    ScopeChanged,
}

impl AwayBriefingErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::IntervalNotFound => "away interval does not exist",
            Self::ScopeChanged => {
                "Away briefing authorization scope changed; restart from the first page"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TeamErrorKind {
    InvalidSeatInput(SeatInputKind),
    SeatNotFound,
    /// Another seat in the project already has this name, ignoring case and surrounding space.
    SeatNameTaken(SeatId),
    /// Another seat in the project already shows this icon.
    SeatIconTaken(SeatId),
    /// A seat with a running run cannot be removed.
    SeatRunning,
    /// Neither the project lead nor the calling seat can be removed.
    LeadSeatRemoval,
    ProjectLead(ProjectLeadErrorKind),
    Pod(PodErrorKind),
    /// A pod, mission or slice still has seats, children or work that refer to it.
    ObjectInUse(ObjectUse),
}

/// Whether historical references required keeping the object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TeamObjectRemoval {
    Deleted,
    Retired,
}

/// What still refers to a team object that cannot be removed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ObjectUse {
    pub seats: u32,
    pub slices: u32,
    pub routines: u32,
    pub tasks: u32,
    pub decisions: u32,
}

impl TeamErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidSeatInput(kind) => kind.message(),
            Self::SeatNotFound => "seat does not belong to the requested project",
            Self::SeatNameTaken(_) => "another seat in this project already has that name",
            Self::SeatIconTaken(_) => "another seat in this project already has that icon",
            Self::SeatRunning => "seat has a running run",
            Self::LeadSeatRemoval => "the project lead and the calling seat cannot be removed",
            Self::ProjectLead(kind) => kind.message(),
            Self::Pod(kind) => kind.message(),
            Self::ObjectInUse(_) => "the pod, mission or slice is still referenced",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectLeadErrorKind {
    InvalidDesignation,
    Unavailable,
}

impl ProjectLeadErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidDesignation => {
                "project lead designation is malformed or points outside its project"
            }
            Self::Unavailable => "project has no active lead designation",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectErrorKind {
    InvalidName,
    InvalidRoot,
    InvalidDefinition,
    DefinitionConflict,
    InvalidSourcePath,
    SourceRevisionChanged,
    NotFound,
    Archived,
    RootInUse,
    FolderNameTaken,
}

impl ProjectErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidName => {
                "project name must be non-empty, contain no control characters, and be at most 128 characters"
            }
            Self::InvalidRoot => "project root must be an absolute UTF-8 path",
            Self::InvalidDefinition => {
                "portable project definition contains invalid or duplicate graph data"
            }
            Self::DefinitionConflict => {
                "portable project definition conflicts with the local project or existing IDs"
            }
            Self::InvalidSourcePath => "project file path or root is invalid",
            Self::SourceRevisionChanged => "portable source reference changed since it was read",
            Self::NotFound => "project does not exist",
            Self::Archived => "project is archived",
            Self::RootInUse => "another project already uses this folder",
            Self::FolderNameTaken => "this project already has a folder with that name",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkErrorKind {
    MissionNotFound,
    SliceNotFound,
    InvalidExecutionInput,
    InvalidOutcome,
    NotFound,
    ExecutionInputNotFound,
    NotAuthorized,
    Blocked,
    EvidenceMismatch,
    Incomplete,
    TaskNotFound,
    TaskNotActive,
    WrongOwner,
}

impl WorkErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::MissionNotFound => "mission does not belong to the requested project",
            Self::SliceNotFound => "slice does not belong to the requested mission and project",
            Self::InvalidExecutionInput => {
                "work execution input is invalid for the requested project"
            }
            Self::InvalidOutcome => "work outcome needs bounded nonblank text and valid evidence",
            Self::NotFound => "task does not contain active work",
            Self::ExecutionInputNotFound => "task has no executable work input",
            Self::NotAuthorized => "work action is not authorized for this actor",
            Self::Blocked => "work obligation is blocked",
            Self::EvidenceMismatch => "work evidence does not match an attached artifact",
            Self::Incomplete => "work obligation chain is not complete",
            Self::TaskNotFound => "task does not exist",
            Self::TaskNotActive => "task is not active",
            Self::WrongOwner => "task owner does not match the command",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PodErrorKind {
    NotFound,
    InvalidName,
    NameAlreadyExists,
}

impl PodErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::NotFound => "pod does not belong to the requested project",
            Self::InvalidName => {
                "pod name must be non-empty, contain no control characters, and be at most 128 characters"
            }
            Self::NameAlreadyExists => "pod name already exists in the project",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoutineErrorKind {
    Invalid,
    NotFound,
}

impl RoutineErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::Invalid => "routine definition or occurrence is invalid",
            Self::NotFound => "routine does not exist in the requested project",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TodoErrorKind {
    InvalidPlan,
    NotAuthorized,
}

impl TodoErrorKind {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidPlan => "todo plan is invalid",
            Self::NotAuthorized => "todo plan access is not authorized for this actor",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeatInputKind {
    Name,
    Role,
    Identity,
    FirstBrief,
    ModelRoute,
}

impl SeatInputKind {
    fn message(self) -> &'static str {
        match self {
            Self::Name => "seat name must be non-empty and contain no control characters",
            Self::Role => {
                "seat role must be a non-empty descriptive value of at most 128 characters"
            }
            Self::Identity => "seat icon or role instructions are invalid",
            Self::FirstBrief => "seat first-task brief must be non-empty and at most 1 MiB",
            Self::ModelRoute => "seat model route identifier is invalid",
        }
    }
}

impl StoreError {
    /// Attaches the original typed failure while preserving the existing context text.
    pub fn caused<E>(context: Self, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        Self::Caused {
            context: Box::new(context),
            source: Box::new(source),
        }
    }

    /// Whether another connection held the database, so every other write would wait it out too.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
        match self {
            Self::Caused { context, .. } => context.is_locked(),
            Self::Persistence(PersistenceError::Sqlite(error)) => matches!(
                error.sqlite_error_code(),
                Some(DatabaseBusy | DatabaseLocked)
            ),
            _ => false,
        }
    }

    /// Reports whether this error, including a source-wrapped error, has the requested category.
    #[must_use]
    pub fn is_kind(&self, expected: &Self) -> bool {
        fn base(error: &StoreError) -> &StoreError {
            match error {
                StoreError::Caused { context, .. } => base(context),
                error => error,
            }
        }

        match (base(self), base(expected)) {
            (Self::Persistence(actual), Self::Persistence(expected)) => {
                std::mem::discriminant(actual) == std::mem::discriminant(expected)
            }
            (Self::Command(actual), Self::Command(expected)) => {
                std::mem::discriminant(actual) == std::mem::discriminant(expected)
            }
            (Self::Read(actual), Self::Read(expected)) => actual == expected,
            (Self::AwayBriefing(actual), Self::AwayBriefing(expected)) => actual == expected,
            (Self::Team(actual), Self::Team(expected)) => actual == expected,
            (Self::Work(actual), Self::Work(expected)) => actual == expected,
            (Self::Todo(actual), Self::Todo(expected)) => actual == expected,
            (Self::Decision(actual), Self::Decision(expected)) => actual == expected,
            (Self::Routine(actual), Self::Routine(expected)) => actual == expected,
            (Self::Run(actual), Self::Run(expected)) => actual == expected,
            (Self::Project(actual), Self::Project(expected)) => actual == expected,
            (Self::Open(actual), Self::Open(expected)) => {
                std::mem::discriminant(actual) == std::mem::discriminant(expected)
            }
            (actual, expected) => {
                std::mem::discriminant(actual) == std::mem::discriminant(expected)
            }
        }
    }
}

/// One project and its validated lead label for the Hull lead's project-list tool.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectListEntry {
    /// Persisted project data and list ordering.
    pub project: hull_core::ProjectListItem,
    /// Designated lead seat, absent when the project has no active designation.
    pub lead_seat: Option<SeatId>,
    /// Display name of the designated lead seat.
    pub lead_seat_name: Option<String>,
}

/// A bounded page of project entries and their lead labels.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectListEntryPage {
    /// Entries in the persisted active-first order.
    pub entries: Vec<ProjectListEntry>,
    /// Offset for the next page when more projects remain.
    pub next_offset: Option<usize>,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    hull_seat: SeatId,
    cursor_key_file: Option<cursor_signing::CursorKeyFile>,
    connection: Mutex<Connection>,
    moved_aside_as: Option<String>,
    _coordinator_lock: File,
}

impl Store {
    #[track_caller]
    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&mut MutexGuard<'_, Connection>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut connection = self.inner.connection.lock().map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::Poisoned),
                PoisonedStoreMutex(source.to_string()),
            )
        })?;
        let hold_started = Instant::now();
        let result = operation(&mut connection);
        let held_for = hold_started.elapsed();
        let warning_after = if cfg!(debug_assertions) {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(1)
        };
        if held_for >= warning_after {
            let caller = std::panic::Location::caller();
            tracing::warn!(
                held_for = ?held_for,
                caller_file = caller.file(),
                caller_line = caller.line(),
                "Store connection mutex held longer than expected"
            );
        }
        result
    }
}

fn validate_project_exists(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    }
}

fn valid_team_text(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 128 && !text.chars().any(char::is_control)
}

fn normalize_project_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if !valid_team_text(name) {
        return Err(StoreError::Project(crate::ProjectErrorKind::InvalidName));
    }
    Ok(name.to_owned())
}

fn to_sql_conversion_error(error: StoreError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
}

fn parse_wake_state(value: &str) -> Result<WakeState, StoreError> {
    match value {
        "pending" => Ok(WakeState::Pending),
        "delivered" => Ok(WakeState::Delivered),
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

fn parse_timestamp(value: &str) -> Result<Timestamp, StoreError> {
    let parsed = value.parse::<jiff::Timestamp>().map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    Timestamp::from_utc(parsed).ok_or(StoreError::Persistence(
        crate::PersistenceError::MalformedRecord,
    ))
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_value(serde_json::Value::String(
        value.to_owned(),
    ))?)
}

#[cfg(test)]
mod store_error_display_tests;
#[cfg(test)]
mod test_support;
