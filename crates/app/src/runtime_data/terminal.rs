//! Terminal read adapter placeholder for the Runtime-owned terminal facade.
//!
//! This module is included as a child of `bootstrap` so it can use the bounded
//! executor and data lifetime. It intentionally does not create PTYs or pretend
//! that missing transport is an empty session.

use super::RuntimeProjectData;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalReadAvailability {
    Unavailable,
}

impl RuntimeProjectData {
    /// Returns an explicit unavailable state until Runtime exports its terminal
    /// session/output facade. View attachment must never start a process.
    pub fn terminal_read_availability(&self) -> TerminalReadAvailability {
        let _ = self.project;
        TerminalReadAvailability::Unavailable
    }
}
