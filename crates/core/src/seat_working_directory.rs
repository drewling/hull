use crate::{ProjectId, ProjectRelativePath, SeatId};
use serde::{Deserialize, Serialize};

/// Durable working-directory preference for one seat in one project.
///
/// `None` selects the registered project root. A saved relative path is only a preference; Runtime
/// resolves and validates it against the current project filesystem before use.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatWorkingDirectory {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub path: Option<ProjectRelativePath>,
}
