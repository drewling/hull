mod bootstrap;
pub(crate) use bootstrap::AnswerSubmissionError;
pub(crate) use bootstrap::ProjectHomeLoadOutcome;
pub(crate) use bootstrap::ProjectHomeTodo;
pub(crate) use bootstrap::ProposalTransitionError;
pub(crate) use bootstrap::TodoPlanLoadState;
pub(crate) use bootstrap::new_work;
pub(crate) use bootstrap::terminal::TerminalViewLoadOutcome;
#[expect(
    unused_imports,
    reason = "Project and Routines screens consume these adapters in their UI steps"
)]
pub(crate) use bootstrap::{
    InboxCountOutcome, ProjectCommandError, ProjectListLoadOutcome, SeatControlRequest, StartedRun,
    WorkStartPlan, routines, user_model,
};
pub use bootstrap::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
    RuntimeProjectData,
};
