//! Records GitHub installs and updates an installed skill only while its files match the record.

use super::super::{
    Runtime, RuntimeError, SkillDefinitionView,
    storage::{
        current_definition_revision, github_skill_installs_path, read_configuration,
        write_configuration,
    },
};
use super::install::{candidate_target_name, package_install_issue};
use crate::skills::{
    SkillDefinitionIdentity,
    discovery::{
        self, GitHubSkillCandidate, GitHubSkillFileChange, GitHubSkillFileChangeKind,
        GitHubSkillInstallIssue, GitHubSkillInstallation, GitHubSkillUpdate,
        GitHubSkillUpdateCheck, GitHubSkillUpdateOutcome,
        github::{LatestRevision, VerifiedSkillPackage},
        install::{InstallTarget, PackageFile},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Finder writes this into any folder it opens; it is never part of a skill.
const FINDER_METADATA: &str = ".DS_Store";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct GitHubInstallRecords {
    installs: Vec<GitHubInstallRecord>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct GitHubInstallRecord {
    /// Installed skill directory.
    path: PathBuf,
    candidate: GitHubSkillCandidate,
    installed_at: jiff::Timestamp,
    /// Git blob SHA of each installed file, by path relative to `path`.
    files: BTreeMap<String, String>,
}

pub(super) struct UpdateCommit {
    pub(super) installs_path: PathBuf,
    pub(super) lock: Arc<Mutex<()>>,
    pub(super) directory: PathBuf,
    pub(super) installed_commit_sha: String,
    pub(super) candidate: GitHubSkillCandidate,
    pub(super) package: VerifiedSkillPackage,
}

impl Runtime {
    /// Asks GitHub whether the default branch has a newer copy of an installed skill.
    pub async fn check_github_skill_update(
        &self,
        identity: SkillDefinitionIdentity,
    ) -> Result<GitHubSkillUpdateCheck, RuntimeError> {
        let (directory, record) = self.github_install_record(&identity).await?;
        let candidate = &record.candidate;
        let latest = discovery::github::latest_revision(
            &candidate.repository,
            &candidate.skill_path,
            &candidate.commit_sha,
            &candidate.directory_tree_sha,
        )
        .await;
        let latest = match latest {
            Err(issue) => return Ok(GitHubSkillUpdateCheck::Failed(issue)),
            Ok(LatestRevision::Unchanged) => return Ok(GitHubSkillUpdateCheck::UpToDate),
            Ok(LatestRevision::Changed(latest)) => latest,
        };
        let files = record.files.clone();
        let local_edits = self
            .blocking_call(move || local_edits(&directory, &files))
            .await?;
        let changes = file_changes(&record.files, &latest.files, &latest.lines);
        Ok(GitHubSkillUpdateCheck::Available(Box::new(
            GitHubSkillUpdate {
                installed_commit_sha: record.candidate.commit_sha,
                candidate: latest.candidate,
                changes,
                local_edits,
            },
        )))
    }

    /// Replaces the installed copy with the checked revision unless the user edited it.
    pub async fn update_github_skill(
        &self,
        identity: SkillDefinitionIdentity,
        update: GitHubSkillUpdate,
    ) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
        let (directory, record) = self.github_install_record(&identity).await?;
        if record.candidate.commit_sha != update.installed_commit_sha
            || record.candidate.repository != update.candidate.repository
            || record.candidate.skill_path != update.candidate.skill_path
        {
            return Ok(GitHubSkillUpdateOutcome::Rejected(
                GitHubSkillInstallIssue::CandidateChanged,
            ));
        }
        let edited_directory = directory.clone();
        let local_edits = self
            .blocking_call(move || local_edits(&edited_directory, &record.files))
            .await?;
        if !local_edits.is_empty() {
            return Ok(GitHubSkillUpdateOutcome::LocalChanges(local_edits));
        }
        let package = match discovery::github::prepare_candidate(update.candidate.clone()).await {
            Ok(package) => package,
            Err(issue) => return Ok(GitHubSkillUpdateOutcome::Rejected(issue)),
        };
        let commit = UpdateCommit {
            installs_path: github_skill_installs_path(&self.inner.artifact_root),
            lock: Arc::clone(&self.inner.skill_config_lock),
            directory,
            installed_commit_sha: update.installed_commit_sha,
            candidate: update.candidate,
            package,
        };
        self.blocking_call(move || commit_update(commit)).await
    }

    async fn github_install_record(
        &self,
        identity: &SkillDefinitionIdentity,
    ) -> Result<(PathBuf, GitHubInstallRecord), RuntimeError> {
        let SkillDefinitionIdentity::File { canonical_path, .. } = identity else {
            return Err(RuntimeError::SkillDefinitionUnavailable);
        };
        let directory = canonical_path
            .parent()
            .ok_or(RuntimeError::SkillDefinitionUnavailable)?
            .to_path_buf();
        let installs_path = github_skill_installs_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let records: GitHubInstallRecords = read_configuration(&installs_path)?;
            let record = records
                .installs
                .into_iter()
                .find(|record| record.path == directory)
                .ok_or(RuntimeError::SkillDefinitionUnavailable)?;
            Ok((directory, record))
        })
        .await
    }
}

/// Fills `github` on definitions whose directory Hull installed from GitHub. Caller holds the lock.
pub(in crate::skill_management) fn attach_installations(
    installs_path: &Path,
    definitions: &mut [SkillDefinitionView],
) -> Result<(), RuntimeError> {
    let records: GitHubInstallRecords = read_configuration(installs_path)?;
    for definition in definitions {
        let SkillDefinitionIdentity::File { canonical_path, .. } = &definition.identity else {
            continue;
        };
        definition.github = records
            .installs
            .iter()
            .find(|record| Some(record.path.as_path()) == canonical_path.parent())
            .map(|record| GitHubSkillInstallation {
                repository: record.candidate.repository.clone(),
                skill_path: record.candidate.skill_path.clone(),
                commit_sha: record.candidate.commit_sha.clone(),
                installed_at: record.installed_at,
            });
    }
    Ok(())
}

/// Records a completed install, replacing any record for the same directory. Caller holds the lock.
pub(super) fn record_install(
    installs_path: &Path,
    directory: PathBuf,
    candidate: GitHubSkillCandidate,
    files: BTreeMap<String, String>,
) -> Result<(), RuntimeError> {
    let mut records: GitHubInstallRecords = read_configuration(installs_path)?;
    records.installs.retain(|record| record.path != directory);
    records.installs.push(GitHubInstallRecord {
        path: directory,
        candidate,
        installed_at: jiff::Timestamp::now(),
        files,
    });
    write_configuration(installs_path, &records)
}

pub(super) fn package_blob_shas(files: &[PackageFile]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|file| {
            (
                file.relative_path.clone(),
                discovery::github::git_blob_sha(&file.bytes),
            )
        })
        .collect()
}

pub(super) fn commit_update(
    commit: UpdateCommit,
) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
    let _guard = commit
        .lock
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let records: GitHubInstallRecords = read_configuration(&commit.installs_path)?;
    let Some(record) = records
        .installs
        .iter()
        .find(|record| record.path == commit.directory)
    else {
        return Err(RuntimeError::SkillDefinitionUnavailable);
    };
    if record.candidate.commit_sha != commit.installed_commit_sha {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    }
    let local_edits = local_edits(&commit.directory, &record.files)?;
    if !local_edits.is_empty() {
        return Ok(GitHubSkillUpdateOutcome::LocalChanges(local_edits));
    }
    let (Some(root), Ok(name)) = (
        commit.directory.parent(),
        candidate_target_name(&commit.candidate),
    ) else {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    };
    if root.join(name) != commit.directory {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    }
    let root_identity = match discovery::install::inspect_install_target(root, name) {
        Ok((identity, true)) => identity,
        Ok((_, false)) => {
            return Ok(GitHubSkillUpdateOutcome::Rejected(
                GitHubSkillInstallIssue::DestinationChanged,
            ));
        }
        Err(error) => {
            return Ok(GitHubSkillUpdateOutcome::Rejected(package_install_issue(
                error,
            )));
        }
    };
    let files = package_blob_shas(&commit.package.files);
    if let Err(error) = discovery::install::install_package(
        root,
        &commit.candidate,
        commit.package,
        root_identity,
        InstallTarget::Replace,
    ) {
        return Ok(GitHubSkillUpdateOutcome::Rejected(package_install_issue(
            error,
        )));
    }
    record_install(
        &commit.installs_path,
        commit.directory.clone(),
        commit.candidate,
        files,
    )?;
    let revision = current_definition_revision(&commit.directory.join("SKILL.md"))?;
    Ok(GitHubSkillUpdateOutcome::Updated { revision })
}

/// Lists installed files that differ from the record, including added and removed ones.
fn local_edits(
    directory: &Path,
    recorded: &BTreeMap<String, String>,
) -> Result<Vec<String>, RuntimeError> {
    let mut found = BTreeMap::new();
    let mut unsupported = Vec::new();
    collect_blob_shas(directory, "", &mut found, &mut unsupported)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    let mut edits: Vec<String> = found
        .iter()
        .filter(|(path, sha)| recorded.get(*path) != Some(*sha))
        .map(|(path, _)| path.clone())
        .chain(
            recorded
                .keys()
                .filter(|path| !found.contains_key(*path))
                .cloned(),
        )
        .chain(unsupported)
        .collect();
    edits.sort();
    Ok(edits)
}

fn collect_blob_shas(
    directory: &Path,
    prefix: &str,
    found: &mut BTreeMap<String, String>,
    unsupported: &mut Vec<String>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == FINDER_METADATA {
            continue;
        }
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_blob_shas(&entry.path(), &relative, found, unsupported)?;
        } else if file_type.is_file() {
            let mut bytes = Vec::new();
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(entry.path())?
                .take(discovery::github::PACKAGE_BYTE_LIMIT + 1)
                .read_to_end(&mut bytes)?;
            found.insert(relative, discovery::github::git_blob_sha(&bytes));
        } else {
            unsupported.push(relative);
        }
    }
    Ok(())
}

fn file_changes(
    installed: &BTreeMap<String, String>,
    latest: &BTreeMap<String, String>,
    lines: &std::collections::HashMap<String, (u64, u64)>,
) -> Vec<GitHubSkillFileChange> {
    let change = |path: &String, kind| GitHubSkillFileChange {
        path: path.clone(),
        kind,
        lines: lines.get(path).copied(),
    };
    let mut changes: Vec<_> = latest
        .iter()
        .filter_map(|(path, sha)| match installed.get(path) {
            None => Some(change(path, GitHubSkillFileChangeKind::Added)),
            Some(installed_sha) if installed_sha != sha => {
                Some(change(path, GitHubSkillFileChangeKind::Modified))
            }
            Some(_) => None,
        })
        .chain(
            installed
                .keys()
                .filter(|path| !latest.contains_key(*path))
                .map(|path| change(path, GitHubSkillFileChangeKind::Removed)),
        )
        .collect();
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    changes
}

#[cfg(test)]
mod tests;
