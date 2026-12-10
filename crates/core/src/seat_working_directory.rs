use crate::{ProjectId, ProjectRelativePath, SeatId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Durable working-directory preference for one seat in one project.
///
/// `checkout` is the seat's own Git worktree, else the project root is its checkout. `path` is
/// relative to that checkout; `None` selects the checkout itself. A saved path is only a
/// preference; Runtime resolves and validates it against the filesystem before use.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatWorkingDirectory {
    pub project: ProjectId,
    pub seat: SeatId,
    pub checkout: Option<PathBuf>,
    pub path: Option<ProjectRelativePath>,
}
