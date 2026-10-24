//! Runtime-backed terminal session and output reads.
//!
//! This adapter observes existing sessions only. It never launches a process or
//! owns a PTY, and it returns data tagged with the selection epoch that requested it.

use hull_runtime::{TerminalCursor, TerminalOutputPage, TerminalSessionInfo};

use super::{ProjectLoadError, RuntimeProjectData};
use crate::seat_view::SeatViewTarget;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalReadAvailability {
    Unavailable,
}

pub(crate) struct TerminalViewLoadOutcome {
    pub target: SeatViewTarget,
    pub session: Result<Option<TerminalSessionInfo>, ProjectLoadError>,
    pub output: Result<Option<TerminalOutputPage>, ProjectLoadError>,
}

impl RuntimeProjectData {
    /// Reads the current session and one bounded output page without starting or changing it.
    pub(crate) async fn load_terminal_view(
        &self,
        target: SeatViewTarget,
    ) -> TerminalViewLoadOutcome {
        if target.project != self.project {
            return TerminalViewLoadOutcome {
                target,
                session: Err(ProjectLoadError::Runtime),
                output: Err(ProjectLoadError::Runtime),
            };
        }

        let guard = match self.tracker.begin() {
            super::ReadAdmission::Acquired(guard) => guard,
            super::ReadAdmission::Busy => {
                return TerminalViewLoadOutcome {
                    target,
                    session: Err(ProjectLoadError::Busy),
                    output: Err(ProjectLoadError::Busy),
                };
            }
            super::ReadAdmission::Closed => {
                return TerminalViewLoadOutcome {
                    target,
                    session: Err(ProjectLoadError::ExecutorStopped),
                    output: Err(ProjectLoadError::ExecutorStopped),
                };
            }
        };

        let runtime = self.runtime.clone();
        let project = target.project;
        let seat = target.seat;
        let task = self.executor.spawn(async move {
            let _guard = guard;
            let session = runtime
                .terminal_session(project, seat)
                .await
                .map_err(ProjectLoadError::from);
            let output = match &session {
                Ok(Some(info)) => runtime
                    .terminal_output(
                        project,
                        seat,
                        TerminalCursor {
                            session: info.session,
                            after_sequence: info.first_sequence.saturating_sub(1),
                        },
                        64 * 1024,
                    )
                    .await
                    .map(Some)
                    .map_err(ProjectLoadError::from),
                Ok(None) => Ok(None),
                Err(ProjectLoadError::Busy) => Err(ProjectLoadError::Busy),
                Err(ProjectLoadError::ExecutorStopped) => Err(ProjectLoadError::ExecutorStopped),
                Err(ProjectLoadError::Runtime) => Err(ProjectLoadError::Runtime),
            };
            (session, output)
        });

        match task.await {
            Ok((session, output)) => TerminalViewLoadOutcome {
                target,
                session,
                output,
            },
            Err(_) => TerminalViewLoadOutcome {
                target,
                session: Err(ProjectLoadError::ExecutorStopped),
                output: Err(ProjectLoadError::ExecutorStopped),
            },
        }
    }

    /// Kept until the retained SeatView consumes the async terminal snapshot.
    pub(crate) fn terminal_read_availability(&self) -> TerminalReadAvailability {
        let _ = self.project;
        TerminalReadAvailability::Unavailable
    }
}
