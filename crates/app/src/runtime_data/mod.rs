mod bootstrap;
pub(crate) use bootstrap::AnswerSubmissionError;
#[expect(
    unused_imports,
    reason = "AppShell mounts the composer after its component API lands"
)]
pub(crate) use bootstrap::new_work;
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
