use super::super::{GitHubSkillCandidate, GitHubSkillIssue};
use super::{
    SKILL_FILE_BYTE_LIMIT,
    client::{PinnedGitHubClient, TreeEntry, TreeResponse, request_issue},
    scan::{package_files, parse_skill_metadata},
    validation::{git_blob_sha, safe_git_path, valid_repository_id, valid_sha},
};
use crate::skills::discovery::install::PackageFile;
use std::time::Duration;

const INSTALL_DEADLINE: Duration = Duration::from_secs(300);

pub(crate) struct VerifiedSkillPackage {
    pub(crate) files: Vec<PackageFile>,
}

pub(crate) async fn prepare_candidate(
    candidate: GitHubSkillCandidate,
) -> Result<VerifiedSkillPackage, GitHubSkillIssue> {
    let deadline =
        tokio::time::timeout(INSTALL_DEADLINE, prepare_candidate_inner(&candidate)).await;
    match deadline {
        Err(_) => Err(GitHubSkillIssue::RequestTimedOut),
        Ok(result) => result,
    }
}

async fn prepare_candidate_inner(
    candidate: &GitHubSkillCandidate,
) -> Result<VerifiedSkillPackage, GitHubSkillIssue> {
    validate_install_candidate(candidate)?;
    let client = PinnedGitHubClient::connect().await.map_err(request_issue)?;
    let tree = fetch_candidate_tree(&client, candidate).await?;
    let entries = verify_candidate_tree(candidate, &tree)?;
    let files = fetch_package_files(&client, candidate, &entries).await?;
    verify_skill_metadata(candidate, &files)?;
    Ok(VerifiedSkillPackage { files })
}

pub(crate) fn validate_install_candidate(
    candidate: &GitHubSkillCandidate,
) -> Result<(), GitHubSkillIssue> {
    if !valid_repository_id(&candidate.repository)
        || candidate.repository.owner != candidate.repository.owner.to_ascii_lowercase()
        || candidate.repository.repo != candidate.repository.repo.to_ascii_lowercase()
        || !valid_sha(&candidate.commit_sha)
        || !valid_sha(&candidate.tree_sha)
        || !valid_sha(&candidate.directory_tree_sha)
        || !valid_sha(&candidate.skill_blob_sha)
        || !safe_git_path(&candidate.skill_path)
        || !crate::skills::metadata::valid_name(&candidate.name)
        || candidate.description.is_empty()
        || candidate.description.len() > SKILL_FILE_BYTE_LIMIT
    {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    Ok(())
}

async fn fetch_candidate_tree(
    client: &PinnedGitHubClient,
    candidate: &GitHubSkillCandidate,
) -> Result<TreeResponse, GitHubSkillIssue> {
    let commit_tree = client
        .commit_tree(&candidate.repository, &candidate.commit_sha)
        .await
        .map_err(request_issue)?;
    if commit_tree != candidate.tree_sha {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    let tree = client
        .recursive_tree(&candidate.repository, &candidate.tree_sha)
        .await
        .map_err(request_issue)?;
    if tree.truncated {
        return Err(GitHubSkillIssue::TreeTruncated);
    }
    Ok(tree)
}

fn verify_candidate_tree<'a>(
    candidate: &GitHubSkillCandidate,
    tree: &'a TreeResponse,
) -> Result<Vec<&'a TreeEntry>, GitHubSkillIssue> {
    let skill_file_path = format!("{}/SKILL.md", candidate.skill_path);
    let skill_entry = tree
        .tree
        .iter()
        .find(|entry| entry.path == skill_file_path)
        .ok_or(GitHubSkillIssue::CandidateChanged)?;
    if skill_entry.sha != candidate.skill_blob_sha
        || skill_entry.object_type != "blob"
        || !matches!(skill_entry.mode.as_str(), "100644" | "100755")
    {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    let directory_tree_sha = tree
        .tree
        .iter()
        .find(|entry| {
            entry.path == candidate.skill_path
                && entry.object_type == "tree"
                && entry.mode == "040000"
        })
        .map(|entry| entry.sha.as_str())
        .ok_or(GitHubSkillIssue::CandidateChanged)?;
    if directory_tree_sha != candidate.directory_tree_sha {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    let package = package_files(&tree.tree, &candidate.skill_path)?;
    if package.file_count != candidate.file_count || package.total_bytes != candidate.total_bytes {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    let prefix = format!("{}/", candidate.skill_path);
    Ok(tree
        .tree
        .iter()
        .filter(|entry| entry.path.starts_with(&prefix) && entry.object_type == "blob")
        .collect())
}

async fn fetch_package_files(
    client: &PinnedGitHubClient,
    candidate: &GitHubSkillCandidate,
    entries: &[&TreeEntry],
) -> Result<Vec<PackageFile>, GitHubSkillIssue> {
    let prefix = format!("{}/", candidate.skill_path);
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        let relative_path = entry
            .path
            .strip_prefix(&prefix)
            .ok_or(GitHubSkillIssue::UnsafePackage)?;
        if !safe_git_path(relative_path) {
            return Err(GitHubSkillIssue::UnsafePackage);
        }
        let bytes = client
            .raw_file(&candidate.repository, &candidate.commit_sha, &entry.path)
            .await
            .map_err(request_issue)?;
        let size = entry.size.ok_or(GitHubSkillIssue::InvalidResponse)?;
        if bytes.len() as u64 != size || git_blob_sha(&bytes) != entry.sha {
            return Err(GitHubSkillIssue::CandidateChanged);
        }
        files.push(PackageFile {
            relative_path: relative_path.to_owned(),
            bytes,
            executable: entry.mode == "100755",
        });
    }
    Ok(files)
}

fn verify_skill_metadata(
    candidate: &GitHubSkillCandidate,
    files: &[PackageFile],
) -> Result<(), GitHubSkillIssue> {
    let skill = files
        .iter()
        .find(|file| file.relative_path == "SKILL.md")
        .ok_or(GitHubSkillIssue::CandidateChanged)?;
    let (name, description) =
        parse_skill_metadata(&skill.bytes).map_err(|()| GitHubSkillIssue::CandidateChanged)?;
    if name != candidate.name || description != candidate.description {
        return Err(GitHubSkillIssue::CandidateChanged);
    }
    Ok(())
}
