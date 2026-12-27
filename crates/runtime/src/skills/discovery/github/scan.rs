use super::super::{
    GitHubSkillCandidate, GitHubSkillIssue, GitHubSkillRepository, GitHubSkillRepositoryId,
    GitHubSkillScan, GitHubSkillScanStatus,
};
use super::{
    PACKAGE_BYTE_LIMIT, PACKAGE_FILE_LIMIT, SKILL_FILE_BYTE_LIMIT, SOURCE_METADATA_BYTE_LIMIT,
    SOURCE_SKILL_ENTRY_LIMIT,
    client::{PinnedGitHubClient, request_issue},
    validation::{git_blob_sha, safe_git_path},
};
use crate::skills::metadata::valid_name;
use serde::Deserialize;
use std::time::Duration;

const SCAN_DEADLINE: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
struct RemoteFrontmatter {
    name: Option<String>,
    description: Option<String>,
}

pub(crate) async fn scan_repository(repository: GitHubSkillRepositoryId) -> GitHubSkillScan {
    let public_repository = GitHubSkillRepository {
        canonical_url: repository.canonical_url(),
        id: repository.clone(),
    };
    let result = tokio::time::timeout(SCAN_DEADLINE, scan_inner(&repository)).await;
    let (candidates, status) = match result {
        Err(_) => (
            Vec::new(),
            GitHubSkillScanStatus::Incomplete(GitHubSkillIssue::RequestTimedOut),
        ),
        Ok(Ok(candidates)) => (candidates, GitHubSkillScanStatus::Complete),
        Ok(Err((issue, candidates))) => (candidates, GitHubSkillScanStatus::Incomplete(issue)),
    };
    GitHubSkillScan {
        repository: public_repository,
        status,
        candidates,
    }
}

async fn scan_inner(
    repository: &GitHubSkillRepositoryId,
) -> Result<Vec<GitHubSkillCandidate>, (GitHubSkillIssue, Vec<GitHubSkillCandidate>)> {
    let client = PinnedGitHubClient::connect()
        .await
        .map_err(|error| (request_issue(error), Vec::new()))?;
    let (commit_sha, tree_sha) = client
        .latest_commit(repository)
        .await
        .map_err(|error| (request_issue(error), Vec::new()))?;
    let tree = client
        .recursive_tree(repository, &tree_sha)
        .await
        .map_err(|error| (request_issue(error), Vec::new()))?;
    if tree.truncated {
        return Err((GitHubSkillIssue::TreeTruncated, Vec::new()));
    }
    CandidateScan {
        client: &client,
        repository,
        commit_sha: &commit_sha,
        tree_sha: &tree_sha,
        entries: &tree.tree,
    }
    .build()
    .await
}

pub(super) fn source_skill_entries(
    entries: &[super::client::TreeEntry],
) -> Result<Vec<&super::client::TreeEntry>, GitHubSkillIssue> {
    let mut skill_entries = Vec::new();
    let mut metadata_bytes = 0_usize;
    for entry in entries
        .iter()
        .filter(|entry| entry.path.ends_with("/SKILL.md"))
    {
        if skill_entries.len() == SOURCE_SKILL_ENTRY_LIMIT {
            return Err(GitHubSkillIssue::PackageLimitExceeded);
        }
        let size = entry.size.ok_or(GitHubSkillIssue::InvalidResponse)?;
        if size > SKILL_FILE_BYTE_LIMIT as u64 {
            return Err(GitHubSkillIssue::PackageLimitExceeded);
        }
        metadata_bytes = metadata_bytes
            .checked_add(size as usize)
            .ok_or(GitHubSkillIssue::PackageLimitExceeded)?;
        if metadata_bytes > SOURCE_METADATA_BYTE_LIMIT {
            return Err(GitHubSkillIssue::PackageLimitExceeded);
        }
        skill_entries.push(entry);
    }
    Ok(skill_entries)
}

pub(super) struct CandidateScan<'a> {
    pub(super) client: &'a PinnedGitHubClient,
    pub(super) repository: &'a GitHubSkillRepositoryId,
    pub(super) commit_sha: &'a str,
    pub(super) tree_sha: &'a str,
    pub(super) entries: &'a [super::client::TreeEntry],
}

impl CandidateScan<'_> {
    async fn build(
        &self,
    ) -> Result<Vec<GitHubSkillCandidate>, (GitHubSkillIssue, Vec<GitHubSkillCandidate>)> {
        let skill_entries =
            source_skill_entries(self.entries).map_err(|issue| (issue, Vec::new()))?;
        let mut candidates = Vec::new();
        for entry in skill_entries {
            match self.candidate(entry).await {
                Ok(candidate) => candidates.push(candidate),
                Err(issue) => return Err((issue, candidates)),
            }
        }
        Ok(candidates)
    }

    pub(super) async fn candidate(
        &self,
        entry: &super::client::TreeEntry,
    ) -> Result<GitHubSkillCandidate, GitHubSkillIssue> {
        if entry.object_type != "blob"
            || !matches!(entry.mode.as_str(), "100644" | "100755")
            || !safe_git_path(&entry.path)
        {
            return Err(GitHubSkillIssue::UnsafePackage);
        }
        let skill_directory = entry
            .path
            .strip_suffix("/SKILL.md")
            .ok_or(GitHubSkillIssue::UnsafePackage)?;
        let size = entry.size.ok_or(GitHubSkillIssue::InvalidResponse)?;
        let directory_tree_sha = self
            .entries
            .iter()
            .find_map(|candidate| {
                (candidate.path == skill_directory
                    && candidate.object_type == "tree"
                    && candidate.mode == "040000")
                    .then(|| candidate.sha.clone())
            })
            .ok_or(GitHubSkillIssue::InvalidResponse)?;
        let package = package_files(self.entries, skill_directory)?;
        let bytes = self
            .client
            .raw_file(self.repository, self.commit_sha, &entry.path)
            .await
            .map_err(request_issue)?;
        if bytes.len() as u64 != size || git_blob_sha(&bytes) != entry.sha {
            return Err(GitHubSkillIssue::CandidateChanged);
        }
        let (name, description) =
            parse_skill_metadata(&bytes).map_err(|()| GitHubSkillIssue::CandidateChanged)?;
        Ok(GitHubSkillCandidate {
            repository: self.repository.clone(),
            commit_sha: self.commit_sha.to_owned(),
            tree_sha: self.tree_sha.to_owned(),
            directory_tree_sha,
            skill_path: skill_directory.to_owned(),
            skill_blob_sha: entry.sha.clone(),
            name,
            description,
            file_count: package.file_count,
            total_bytes: package.total_bytes,
        })
    }
}

pub(super) struct PackageSummary {
    pub(super) file_count: usize,
    pub(super) total_bytes: u64,
}

pub(super) fn package_files(
    entries: &[super::client::TreeEntry],
    skill_directory: &str,
) -> Result<PackageSummary, GitHubSkillIssue> {
    if !safe_git_path(skill_directory) {
        return Err(GitHubSkillIssue::UnsafePackage);
    }
    let prefix = format!("{skill_directory}/");
    let mut file_count = 0_usize;
    let mut total_bytes = 0_u64;
    for entry in entries
        .iter()
        .filter(|entry| entry.path.starts_with(&prefix))
    {
        let relative = entry
            .path
            .strip_prefix(&prefix)
            .ok_or(GitHubSkillIssue::UnsafePackage)?;
        if !safe_git_path(relative) {
            return Err(GitHubSkillIssue::UnsafePackage);
        }
        match (entry.object_type.as_str(), entry.mode.as_str()) {
            ("tree", "040000") => {}
            ("blob", "100644" | "100755") => {
                let size = entry.size.ok_or(GitHubSkillIssue::InvalidResponse)?;
                if size > SKILL_FILE_BYTE_LIMIT as u64 {
                    return Err(GitHubSkillIssue::PackageLimitExceeded);
                }
                file_count = file_count
                    .checked_add(1)
                    .ok_or(GitHubSkillIssue::PackageLimitExceeded)?;
                total_bytes = total_bytes
                    .checked_add(size)
                    .ok_or(GitHubSkillIssue::PackageLimitExceeded)?;
                if file_count > PACKAGE_FILE_LIMIT || total_bytes > PACKAGE_BYTE_LIMIT {
                    return Err(GitHubSkillIssue::PackageLimitExceeded);
                }
            }
            _ => return Err(GitHubSkillIssue::UnsafePackage),
        }
    }
    if file_count == 0 {
        return Err(GitHubSkillIssue::InvalidResponse);
    }
    Ok(PackageSummary {
        file_count,
        total_bytes,
    })
}

pub(super) fn parse_skill_metadata(bytes: &[u8]) -> Result<(String, String), ()> {
    let content = std::str::from_utf8(bytes).map_err(|_| ())?;
    let first_line_end = content.find('\n').ok_or(())? + 1;
    if content[..first_line_end].trim_end_matches(['\r', '\n']) != "---" {
        return Err(());
    }
    let rest = &content[first_line_end..];
    let mut offset = 0;
    let mut yaml_end = None;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            yaml_end = Some(offset);
            break;
        }
        offset += line.len();
    }
    let yaml = yaml_end.map(|end| &rest[..end]).ok_or(())?;
    let metadata: RemoteFrontmatter = serde_yaml_ng::from_str(yaml).map_err(|_| ())?;
    let name = metadata.name.filter(|name| valid_name(name)).ok_or(())?;
    let description = metadata
        .description
        .filter(|description| !description.trim().is_empty())
        .ok_or(())?;
    Ok((name, description))
}
