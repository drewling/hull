use super::super::{
    GitHubSkillCandidate, GitHubSkillFileChange, GitHubSkillFileChangeKind,
    GitHubSkillInstallIssue, GitHubSkillRepositoryId, GitHubSkillScanIssue,
};
use super::client::{PinnedGitHubClient, install_issue};
use super::scan::CandidateScan;
use std::{collections::BTreeMap, time::Duration};

const CHECK_DEADLINE: Duration = Duration::from_secs(120);

/// The skill as it is at the default branch head, when its directory changed.
pub(crate) struct LatestSkill {
    pub(crate) candidate: GitHubSkillCandidate,
    pub(crate) changes: Vec<GitHubSkillFileChange>,
}

pub(crate) enum LatestRevision {
    Unchanged,
    Changed(Box<LatestSkill>),
}

/// Resolves the default branch head and compares the skill directory with the installed tree.
pub(crate) async fn latest_revision(
    repository: &GitHubSkillRepositoryId,
    skill_path: &str,
    installed_commit_sha: &str,
    installed_directory_tree_sha: &str,
) -> Result<LatestRevision, GitHubSkillInstallIssue> {
    tokio::time::timeout(
        CHECK_DEADLINE,
        latest_revision_inner(
            repository,
            skill_path,
            installed_commit_sha,
            installed_directory_tree_sha,
        ),
    )
    .await
    .unwrap_or(Err(GitHubSkillInstallIssue::RequestTimedOut))
}

async fn latest_revision_inner(
    repository: &GitHubSkillRepositoryId,
    skill_path: &str,
    installed_commit_sha: &str,
    installed_directory_tree_sha: &str,
) -> Result<LatestRevision, GitHubSkillInstallIssue> {
    let client = PinnedGitHubClient::connect().await.map_err(install_issue)?;
    let (commit_sha, tree_sha) = client
        .latest_commit(repository)
        .await
        .map_err(install_issue)?;
    if commit_sha == installed_commit_sha {
        return Ok(LatestRevision::Unchanged);
    }
    let tree = client
        .recursive_tree(repository, &tree_sha)
        .await
        .map_err(install_issue)?;
    if tree.truncated {
        return Err(GitHubSkillInstallIssue::TreeTruncated);
    }
    let directory = tree
        .tree
        .iter()
        .find(|entry| entry.path == skill_path && entry.object_type == "tree")
        .ok_or(GitHubSkillInstallIssue::CandidateChanged)?;
    if directory.sha == installed_directory_tree_sha {
        return Ok(LatestRevision::Unchanged);
    }
    let skill_file = format!("{skill_path}/SKILL.md");
    let entry = tree
        .tree
        .iter()
        .find(|entry| entry.path == skill_file)
        .ok_or(GitHubSkillInstallIssue::CandidateChanged)?;
    let candidate = CandidateScan {
        client: &client,
        repository,
        commit_sha: &commit_sha,
        tree_sha: &tree_sha,
        entries: &tree.tree,
    }
    .candidate(entry)
    .await
    .map_err(scan_install_issue)?;
    let prefix = format!("{skill_path}/");
    let installed_tree = client
        .recursive_tree(repository, installed_directory_tree_sha)
        .await
        .map_err(install_issue)?;
    if installed_tree.truncated {
        return Err(GitHubSkillInstallIssue::TreeTruncated);
    }
    let changes = changed_files(&installed_tree.tree, &tree.tree, &prefix);
    // GitHub caps compare at 300 repository-wide files; use it only for optional line counts.
    let stats = client
        .compare(repository, installed_commit_sha, &commit_sha)
        .await
        .map_err(install_issue)?;
    let line_counts: BTreeMap<_, _> = stats
        .iter()
        .filter(|file| file.additions != 0 || file.deletions != 0)
        .filter_map(|file| {
            Some((
                file.filename.strip_prefix(&prefix)?,
                (file.additions, file.deletions),
            ))
        })
        .collect();
    let changes = changes
        .into_iter()
        .map(|(path, kind)| GitHubSkillFileChange {
            path: path.to_owned(),
            kind,
            lines: line_counts.get(path).copied(),
        })
        .collect();
    Ok(LatestRevision::Changed(Box::new(LatestSkill {
        candidate,
        changes,
    })))
}

pub(super) fn changed_files<'a>(
    installed: &'a [super::client::TreeEntry],
    latest: &'a [super::client::TreeEntry],
    prefix: &str,
) -> BTreeMap<&'a str, GitHubSkillFileChangeKind> {
    let mut previous: BTreeMap<_, _> = installed
        .iter()
        .filter(|entry| entry.object_type == "blob")
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut changes = BTreeMap::new();
    for entry in latest.iter().filter(|entry| entry.object_type == "blob") {
        let Some(path) = entry.path.strip_prefix(prefix) else {
            continue;
        };
        let kind = match previous.remove(path) {
            Some(old) if old.sha == entry.sha && old.mode == entry.mode => continue,
            Some(_) => GitHubSkillFileChangeKind::Modified,
            None => GitHubSkillFileChangeKind::Added,
        };
        changes.insert(path, kind);
    }
    for path in previous.into_keys() {
        changes.insert(path, GitHubSkillFileChangeKind::Removed);
    }
    changes
}

fn scan_install_issue(issue: GitHubSkillScanIssue) -> GitHubSkillInstallIssue {
    match issue {
        GitHubSkillScanIssue::NotFoundOrUnavailable
        | GitHubSkillScanIssue::ServiceUnavailable
        | GitHubSkillScanIssue::SourceNotAdded => GitHubSkillInstallIssue::RepositoryUnavailable,
        GitHubSkillScanIssue::AccessDenied => GitHubSkillInstallIssue::AccessDenied,
        GitHubSkillScanIssue::RateLimited => GitHubSkillInstallIssue::RateLimited,
        GitHubSkillScanIssue::NetworkUnavailable => GitHubSkillInstallIssue::NetworkUnavailable,
        GitHubSkillScanIssue::RequestTimedOut => GitHubSkillInstallIssue::RequestTimedOut,
        GitHubSkillScanIssue::InvalidResponse => GitHubSkillInstallIssue::InvalidResponse,
        GitHubSkillScanIssue::ResponseTooLarge => GitHubSkillInstallIssue::ResponseTooLarge,
        GitHubSkillScanIssue::TreeTruncated => GitHubSkillInstallIssue::TreeTruncated,
        GitHubSkillScanIssue::SkillEntryLimitExceeded
        | GitHubSkillScanIssue::MetadataLimitExceeded
        | GitHubSkillScanIssue::PackageLimitExceeded => {
            GitHubSkillInstallIssue::PackageLimitExceeded
        }
        GitHubSkillScanIssue::UnsafeRepositoryPath | GitHubSkillScanIssue::UnsafePackage => {
            GitHubSkillInstallIssue::UnsafePackage
        }
        GitHubSkillScanIssue::SkillDefinitionInvalid | GitHubSkillScanIssue::BlobMismatch => {
            GitHubSkillInstallIssue::CandidateChanged
        }
    }
}
