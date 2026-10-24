mod bootstrap;
pub(crate) use bootstrap::AnswerSubmissionError;
pub(crate) use bootstrap::ProjectHomeLoadOutcome;
#[expect(
    unused_imports,
    reason = "Consumed by the retained SeatView terminal read integration"
)]
pub(crate) use bootstrap::terminal::TerminalViewLoadOutcome;
#[expect(
    unused_imports,
    reason = "The projects-first sidebar consumes these adapters in its next UI step"
)]
pub(crate) use bootstrap::{ProjectCommandError, ProjectListLoadOutcome};
pub(crate) use bootstrap::{SeatControlRequest, TerminalReadAvailability};

pub use bootstrap::{
    ProjectLoadError, ProjectLoadOutcome, ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
    RuntimeProjectData,
};
