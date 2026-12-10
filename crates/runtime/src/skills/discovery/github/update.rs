use super::super::{
    GitHubSkillCandidate, GitHubSkillFileChange, GitHubSkillFileChangeKind,
    GitHubSkillInstallIssue, GitHubSkillRepositoryId, GitHubSkillScanIssue,
};
use super::client::{PinnedGitHubClient, install_issue};
use super::scan::CandidateScan;
use std::time::Duration;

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
    let changes = client
        .compare(repository, installed_commit_sha, &commit_sha)
        .await
        .map_err(install_issue)?
        .into_iter()
        .filter_map(|file| {
            let path = file.filename.strip_prefix(&prefix)?.to_owned();
            let kind = match file.status.as_str() {
                "added" => GitHubSkillFileChangeKind::Added,
                "removed" => GitHubSkillFileChangeKind::Removed,
                _ => GitHubSkillFileChangeKind::Modified,
            };
            // GitHub reports 0 and 0 for a file whose diff it did not compute.
            let lines =
                (file.additions + file.deletions > 0).then_some((file.additions, file.deletions));
            Some(GitHubSkillFileChange { path, kind, lines })
        })
        .collect();
    Ok(LatestRevision::Changed(Box::new(LatestSkill {
        candidate,
        changes,
    })))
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
