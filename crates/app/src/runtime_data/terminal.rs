//! Runtime-backed terminal session and output reads.
//!
//! This adapter reads existing sessions and starts a host-owned shell only on explicit user
//! action. It never owns a PTY, and reads are tagged with the selection epoch that requested them.

use hull_core::{Actor, CommandId, Generation};
use hull_runtime::{
    RuntimeCommand, StartTerminalInput, TerminalCursor, TerminalOutputPage, TerminalSessionInfo,
    TerminalSize,
};

use super::{ProjectLoadError, RuntimeProjectData};
use crate::seat_view::SeatViewTarget;

pub(crate) struct TerminalViewLoadOutcome {
    pub target: SeatViewTarget,
    pub session: Result<Option<TerminalSessionInfo>, ProjectLoadError>,
    pub output: Result<Option<TerminalOutputPage>, ProjectLoadError>,
}

impl RuntimeProjectData {
    /// Starts a host-owned login shell only after the view explicitly requests it.
    pub(crate) async fn start_terminal(
        &self,
        target: SeatViewTarget,
        generation: Option<Generation>,
        control_revision: u64,
    ) -> Result<(), ProjectLoadError> {
        if target.project != self.project {
            return Err(ProjectLoadError::Runtime);
        }
        let runtime = self.runtime.clone();
        let project = target.project;
        let seat = target.seat;
        let task = self.executor.spawn(async move {
            let roster = runtime
                .project_roster(project, super::PROJECT_SEAT_LIMIT)
                .await
                .map_err(ProjectLoadError::from)?;
            let root = terminal_root(roster.project.root)?;
            let configuration = runtime
                .register_terminal_configuration(
                    project,
                    root,
                    std::path::PathBuf::from("/bin/sh"),
                    Vec::new(),
                )
                .await
                .map_err(ProjectLoadError::from)?;
            runtime
                .submit(RuntimeCommand::StartTerminal(StartTerminalInput {
                    command_id: CommandId::new(),
                    project,
                    seat,
                    expected_generation: generation,
                    expected_control_revision: control_revision,
                    actor: Actor::User,
                    configuration,
                    size: TerminalSize {
                        rows: 24,
                        columns: 80,
                    },
                }))
                .await
                .map_err(ProjectLoadError::from)?;
            Ok(())
        });
        task.await.map_err(|_| ProjectLoadError::ExecutorStopped)?
    }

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

fn terminal_root(root: Option<std::path::PathBuf>) -> Result<std::path::PathBuf, ProjectLoadError> {
    match root {
        Some(root) => Ok(root),
        None => std::env::current_dir().map_err(|_| ProjectLoadError::Runtime),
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

    use super::{cursor_for_session, terminal_root};

    #[test]
    fn legacy_project_without_root_uses_current_directory_for_terminal() {
        let root = terminal_root(None).expect("legacy project can launch a terminal");
        assert!(root.is_dir());
    }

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
