mod bootstrap;
pub(crate) use bootstrap::AnswerSubmissionError;
pub(crate) use bootstrap::ProjectHomeLoadOutcome;
pub(crate) use bootstrap::new_work;
pub(crate) use bootstrap::terminal::TerminalViewLoadOutcome;
#[expect(
    unused_imports,
    reason = "Project and Routines screens consume these adapters in their UI steps"
)]
pub(crate) use bootstrap::{
    InboxCountOutcome, ProjectCommandError, ProjectListLoadOutcome, routines,
};
pub(crate) use bootstrap::{SeatControlRequest, StartedRun, WorkStartPlan};

pub use bootstrap::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
    RuntimeProjectData,
};
