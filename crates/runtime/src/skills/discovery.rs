//! Explicit discovery of skills in user-added public GitHub repositories.

pub(crate) mod github;
pub(crate) mod install;

use crate::{SkillSourceScope, skills::SkillSourceId};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct GitHubSkillRepositoryId {
    pub owner: String,
    pub repo: String,
}

impl GitHubSkillRepositoryId {
    pub(crate) fn canonical_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    pub(crate) fn canonical_url(&self) -> String {
        format!("https://github.com/{}", self.canonical_name())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillRepository {
    pub id: GitHubSkillRepositoryId,
    pub canonical_url: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillRepositorySuggestion {
    pub id: GitHubSkillRepositoryId,
    pub description: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillRepositories {
    /// Persisted sources explicitly added by the user.
    pub sources: Vec<GitHubSkillRepository>,
    /// Examples are suggestions only and are not persisted or scanned automatically.
    pub suggestions: Vec<GitHubSkillRepositorySuggestion>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitHubSkillRepositoryAddOutcome {
    Added(GitHubSkillRepository),
    AlreadyAdded(GitHubSkillRepository),
    InvalidInput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitHubSkillRepositoryRemoveOutcome {
    Removed,
    NotAdded,
    InvalidId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillScan {
    pub repository: GitHubSkillRepository,
    pub status: GitHubSkillScanStatus,
    pub candidates: Vec<GitHubSkillCandidate>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitHubSkillScanStatus {
    Complete,
    Incomplete(GitHubSkillScanIssue),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitHubSkillScanIssue {
    SourceNotAdded,
    NotFoundOrUnavailable,
    AccessDenied,
    RateLimited,
    ServiceUnavailable,
    NetworkUnavailable,
    RequestTimedOut,
    InvalidResponse,
    ResponseTooLarge,
    TreeTruncated,
    SkillEntryLimitExceeded,
    MetadataLimitExceeded,
    UnsafeRepositoryPath,
    SkillDefinitionInvalid,
    UnsafePackage,
    PackageLimitExceeded,
    BlobMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct GitHubSkillCandidate {
    pub repository: GitHubSkillRepositoryId,
    pub commit_sha: String,
    pub tree_sha: String,
    pub directory_tree_sha: String,
    /// Repository-relative directory containing the selected `SKILL.md`.
    pub skill_path: String,
    pub skill_blob_sha: String,
    pub name: String,
    pub description: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

/// The stable fields a caller receives when a GitHub scan finds an installable skill.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub struct GitHubSkillCandidateIdentity {
    pub repository: GitHubSkillRepositoryId,
    pub commit_sha: String,
    pub skill_path: String,
}

impl GitHubSkillCandidate {
    #[must_use]
    pub fn identity(&self) -> GitHubSkillCandidateIdentity {
        GitHubSkillCandidateIdentity {
            repository: self.repository.clone(),
            commit_sha: self.commit_sha.clone(),
            skill_path: self.skill_path.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillDestination {
    pub scope: SkillSourceScope,
    pub source_id: SkillSourceId,
}

/// Runtime-minted binding between a displayed destination and the selected candidate.
/// The private fields keep App-computed paths from becoming install authority.
#[derive(Debug, Eq, PartialEq)]
pub struct GitHubSkillInstallPreview {
    pub(crate) candidate: Box<GitHubSkillCandidate>,
    pub(crate) destination: GitHubSkillDestination,
    pub(crate) source_root: PathBuf,
    pub(crate) target_path: PathBuf,
    pub(crate) root_identity: install::DirectoryIdentity,
}

impl GitHubSkillInstallPreview {
    pub fn candidate(&self) -> &GitHubSkillCandidate {
        &self.candidate
    }

    pub fn destination(&self) -> &GitHubSkillDestination {
        &self.destination
    }

    pub fn source_root(&self) -> &Path {
        &self.source_root
    }

    pub fn target_path(&self) -> &Path {
        &self.target_path
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum GitHubSkillInstallPreviewOutcome {
    Ready(GitHubSkillInstallPreview),
    Conflict {
        source_root: PathBuf,
        target_path: PathBuf,
    },
    Rejected(GitHubSkillInstallIssue),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitHubSkillInstallOutcome {
    Installed {
        source_id: SkillSourceId,
        path: PathBuf,
        commit_sha: String,
        skill_path: String,
    },
    Conflict {
        path: PathBuf,
    },
    Rejected(GitHubSkillInstallIssue),
}

/// Where an installed skill came from, recorded when Hull installed it from GitHub.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct GitHubSkillInstallation {
    /// Installed skill directory.
    pub path: PathBuf,
    pub candidate: GitHubSkillCandidate,
    pub installed_at: jiff::Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitHubSkillUpdateCheck {
    /// The installed skill directory matches the default branch head.
    UpToDate,
    Available(Box<GitHubSkillUpdate>),
    Failed(GitHubSkillInstallIssue),
}

/// A newer revision found by a check. Passing it back to Runtime is the only way to update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillUpdate {
    pub(crate) installed_commit_sha: String,
    pub(crate) candidate: GitHubSkillCandidate,
    pub changes: Vec<GitHubSkillFileChange>,
    /// The installed files no longer match the installed revision.
    pub edited: bool,
}

impl GitHubSkillUpdate {
    pub fn commit_sha(&self) -> &str {
        &self.candidate.commit_sha
    }

    /// The full GitHub diff between the installed and the newer commit.
    pub fn compare_url(&self) -> String {
        format!(
            "{}/compare/{}...{}",
            self.candidate.repository.canonical_url(),
            self.installed_commit_sha,
            self.candidate.commit_sha
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSkillFileChange {
    /// Path relative to the skill directory.
    pub path: String,
    pub kind: GitHubSkillFileChangeKind,
    /// Added and removed lines, when GitHub's compare computed them.
    pub lines: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitHubSkillFileChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitHubSkillUpdateOutcome {
    /// The new revision is installed; `revision` is its `SKILL.md` definition revision.
    Updated {
        revision: hull_core::ContentHash,
    },
    /// The installed copy was edited and was left unchanged.
    LocalChanges,
    Rejected(GitHubSkillInstallIssue),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitHubSkillInstallIssue {
    SourceNotAdded,
    CandidateChanged,
    RepositoryUnavailable,
    AccessDenied,
    RateLimited,
    NetworkUnavailable,
    RequestTimedOut,
    InvalidResponse,
    ResponseTooLarge,
    TreeTruncated,
    UnsafePackage,
    PackageLimitExceeded,
    DestinationUnavailable,
    DestinationChanged,
    AtomicNoReplaceUnsupported,
    FilesystemFailure,
}
