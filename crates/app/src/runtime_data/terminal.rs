//! Runtime-backed terminal session and output reads.
//!
//! This adapter observes existing sessions only. It never launches a process or
//! owns a PTY, and it returns data tagged with the selection epoch that requested it.

use hull_runtime::{TerminalCursor, TerminalOutputPage, TerminalSessionInfo};

use super::{ProjectLoadError, RuntimeProjectData};
use crate::seat_view::SeatViewTarget;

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
        cursor: Option<TerminalCursor>,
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
                Ok(Some(info)) => {
                    let cursor = cursor_for_session(info, cursor);
                    runtime
                        .terminal_output(project, seat, cursor, 64 * 1024)
                        .await
                        .map(Some)
                        .map_err(ProjectLoadError::from)
                }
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
}

fn cursor_for_session(
    info: &TerminalSessionInfo,
    cursor: Option<TerminalCursor>,
) -> TerminalCursor {
    cursor
        .filter(|cursor| cursor.session == info.session)
        .unwrap_or(TerminalCursor {
            session: info.session,
            after_sequence: info.first_sequence.saturating_sub(1),
        })
}

#[cfg(test)]
mod tests {
    use hull_runtime::{TerminalCursor, TerminalSessionInfo};

    use super::cursor_for_session;

    #[test]
    fn terminal_refresh_continues_from_the_last_sequence_for_the_same_session() {
        let info = TerminalSessionInfo {
            session: hull_core::TerminalSessionId::new(),
            first_sequence: 4,
            live: true,
            ended: false,
            cleanup_uncertain: false,
        };
        let cursor = TerminalCursor {
            session: info.session,
            after_sequence: 18,
        };

        assert_eq!(cursor_for_session(&info, Some(cursor)), cursor);
    }

    #[test]
    fn terminal_refresh_restarts_at_retained_output_for_a_replacement_session() {
        let info = TerminalSessionInfo {
            session: hull_core::TerminalSessionId::new(),
            first_sequence: 9,
            live: true,
            ended: false,
            cleanup_uncertain: false,
        };
        let old_cursor = TerminalCursor {
            session: hull_core::TerminalSessionId::new(),
            after_sequence: 18,
        };

        assert_eq!(
            cursor_for_session(&info, Some(old_cursor)),
            TerminalCursor {
                session: info.session,
                after_sequence: 8,
            }
        );
    }
}
