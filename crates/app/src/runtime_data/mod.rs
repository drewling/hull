mod bootstrap;
pub(crate) use bootstrap::AnswerSubmissionError;
pub(crate) use bootstrap::ProjectHomeLoadOutcome;
pub(crate) use bootstrap::SeatControlRequest;
#[expect(
    unused_imports,
    reason = "AppShell mounts the composer after its component API lands"
)]
pub(crate) use bootstrap::new_work;
pub(crate) use bootstrap::terminal::TerminalViewLoadOutcome;
#[expect(
    unused_imports,
    reason = "The projects-first sidebar consumes these adapters in its next UI step"
)]
pub(crate) use bootstrap::{InboxCountOutcome, ProjectCommandError, ProjectListLoadOutcome};

pub use bootstrap::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
    RuntimeProjectData,
};
