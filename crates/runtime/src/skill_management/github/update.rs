//! Updates a skill installed from GitHub only while its files still match the installed revision.

use super::super::{
    Runtime, RuntimeError, SkillConfiguration, configuration_path,
    storage::{
        current_definition_revision, open_regular_file, read_configuration, write_configuration,
    },
};
use super::install::{candidate_target_name, package_install_issue};
use crate::skills::{
    SkillDefinitionIdentity,
    discovery::{
        self, GitHubSkillCandidate, GitHubSkillInstallation, GitHubSkillIssue, GitHubSkillUpdate,
        GitHubSkillUpdateCheck, GitHubSkillUpdateOutcome,
        github::{LatestRevision, VerifiedSkillPackage},
        install::InstallTarget,
    },
};
#[cfg(unix)]
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Finder writes this into any folder it opens; it is never part of a skill.
const FINDER_METADATA: &[u8] = b".DS_Store";

pub(super) struct UpdateCommit {
    pub(super) config_path: PathBuf,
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
        let installed = self.github_installation(&identity).await?;
        let candidate = &installed.candidate;
        let latest = match discovery::github::latest_revision(
            &candidate.repository,
            &candidate.skill_path,
            &candidate.commit_sha,
            &candidate.directory_tree_sha,
        )
        .await
        {
            Err(issue) => return Ok(GitHubSkillUpdateCheck::Failed(issue)),
            Ok(LatestRevision::Unchanged) => return Ok(GitHubSkillUpdateCheck::UpToDate),
            Ok(LatestRevision::Changed(latest)) => latest,
        };
        let installed_commit_sha = candidate.commit_sha.clone();
        let edited = self
            .blocking_call(move || edited(&installed.path, &installed.candidate))
            .await?;
        Ok(GitHubSkillUpdateCheck::Available(Box::new(
            GitHubSkillUpdate {
                installed_commit_sha,
                candidate: latest.candidate,
                changes: latest.changes,
                edited,
            },
        )))
    }

    /// Replaces the installed copy with the checked revision unless the user edited it.
    pub async fn update_github_skill(
        &self,
        identity: SkillDefinitionIdentity,
        update: GitHubSkillUpdate,
    ) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
        let installed = self.github_installation(&identity).await?;
        if installed.candidate.repository != update.candidate.repository
            || installed.candidate.skill_path != update.candidate.skill_path
        {
            return Ok(GitHubSkillUpdateOutcome::Rejected(
                GitHubSkillIssue::CandidateChanged,
            ));
        }
        let package = match discovery::github::prepare_candidate(update.candidate.clone()).await {
            Ok(package) => package,
            Err(issue) => return Ok(GitHubSkillUpdateOutcome::Rejected(issue)),
        };
        let commit = UpdateCommit {
            config_path: configuration_path(&self.inner.artifact_root),
            lock: Arc::clone(&self.inner.skill_config_lock),
            directory: installed.path,
            installed_commit_sha: update.installed_commit_sha,
            candidate: update.candidate,
            package,
        };
        self.blocking_call(move || commit_update(commit)).await
    }

    async fn github_installation(
        &self,
        identity: &SkillDefinitionIdentity,
    ) -> Result<GitHubSkillInstallation, RuntimeError> {
        let SkillDefinitionIdentity::File { canonical_path, .. } = identity else {
            return Err(RuntimeError::SkillDefinitionUnavailable);
        };
        let directory = canonical_path.parent().map(Path::to_path_buf);
        let config_path = configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration: SkillConfiguration = read_configuration(&config_path)?;
            configuration
                .github_installs
                .into_iter()
                .find(|install| Some(&install.path) == directory.as_ref())
                .ok_or(RuntimeError::SkillDefinitionUnavailable)
        })
        .await
    }
}

/// Records a completed install, replacing any record for the same directory. Caller holds the lock.
pub(super) fn record_install(
    config_path: &Path,
    path: PathBuf,
    candidate: GitHubSkillCandidate,
) -> Result<(), RuntimeError> {
    let mut configuration: SkillConfiguration = read_configuration(config_path)?;
    configuration
        .github_installs
        .retain(|install| install.path != path);
    configuration.github_installs.push(GitHubSkillInstallation {
        path,
        candidate,
        installed_at: jiff::Timestamp::now(),
    });
    write_configuration(config_path, &configuration)
}

pub(super) fn commit_update(
    commit: UpdateCommit,
) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
    let _guard = commit
        .lock
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let configuration: SkillConfiguration = read_configuration(&commit.config_path)?;
    let Some(installed) = configuration
        .github_installs
        .iter()
        .find(|install| install.path == commit.directory)
    else {
        return Err(RuntimeError::SkillDefinitionUnavailable);
    };
    if installed.candidate.commit_sha != commit.installed_commit_sha {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillIssue::CandidateChanged,
        ));
    }
    if edited(&commit.directory, &installed.candidate)? {
        return Ok(GitHubSkillUpdateOutcome::LocalChanges);
    }
    let (Some(root), Ok(name)) = (
        commit.directory.parent(),
        candidate_target_name(&commit.candidate),
    ) else {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillIssue::CandidateChanged,
        ));
    };
    if root.join(name) != commit.directory {
        return Ok(GitHubSkillUpdateOutcome::Rejected(
            GitHubSkillIssue::CandidateChanged,
        ));
    }
    let root_identity = match discovery::install::inspect_install_target(root, name) {
        Ok((identity, true)) => identity,
        Ok((_, false)) => {
            return Ok(GitHubSkillUpdateOutcome::Rejected(
                GitHubSkillIssue::DestinationChanged,
            ));
        }
        Err(error) => {
            return Ok(GitHubSkillUpdateOutcome::Rejected(package_install_issue(
                error,
            )));
        }
    };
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
        &commit.config_path,
        commit.directory.clone(),
        commit.candidate,
    )?;
    let revision = current_definition_revision(&commit.directory.join("SKILL.md"))?;
    Ok(GitHubSkillUpdateOutcome::Updated { revision })
}

/// Whether the installed files differ from the installed revision's Git tree.
fn edited(directory: &Path, installed: &GitHubSkillCandidate) -> Result<bool, RuntimeError> {
    let tree = git_tree_sha(directory)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    Ok(tree.is_none_or(|sha| sha.to_string() != installed.directory_tree_sha))
}

/// The Git tree object ID of a directory, or `None` when Git would not record it because it is empty.
fn git_tree_sha(directory: &Path) -> io::Result<Option<sha1_smol::Digest>> {
    #[cfg(windows)]
    crate::project_root::open_project_directory(directory)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        #[cfg(unix)]
        let name = entry.file_name().as_bytes().to_vec();
        #[cfg(windows)]
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| io::ErrorKind::InvalidData)?
            .into_bytes();
        if name == FINDER_METADATA {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path())?;
        let (mode, sha) = if metadata.file_type().is_symlink()
            || crate::project_root::is_reparse_point(&metadata)
        {
            // Hull never installs links or special files, so this can never match.
            ("120000", git_object_sha("blob", &[]).bytes())
        } else if metadata.is_dir() {
            match git_tree_sha(&entry.path())? {
                Some(sha) => ("40000", sha.bytes()),
                None => continue,
            }
        } else if metadata.is_file() {
            let file = open_regular_file(&entry.path())?;
            #[cfg(unix)]
            let executable = file.metadata()?.permissions().mode() & 0o111 != 0;
            #[cfg(windows)]
            let executable = false;
            let mut bytes = Vec::new();
            file.take(discovery::github::PACKAGE_BYTE_LIMIT + 1)
                .read_to_end(&mut bytes)?;
            let mode = if executable { "100755" } else { "100644" };
            (mode, git_object_sha("blob", &bytes).bytes())
        } else {
            // Hull never installs links or special files, so this can never match.
            ("120000", git_object_sha("blob", &[]).bytes())
        };
        entries.push((mode, name, sha));
    }
    if entries.is_empty() {
        return Ok(None);
    }
    // Git orders a directory as if its name ended in a slash.
    let sort_key = |(mode, name, _): &(&str, Vec<u8>, [u8; 20])| {
        let mut key = name.clone();
        if *mode == "40000" {
            key.push(b'/');
        }
        key
    };
    entries.sort_by_cached_key(sort_key);
    let mut body = Vec::new();
    for (mode, name, sha) in entries {
        body.extend_from_slice(mode.as_bytes());
        body.push(b' ');
        body.extend_from_slice(&name);
        body.push(0);
        body.extend_from_slice(&sha);
    }
    Ok(Some(git_object_sha("tree", &body)))
}

fn git_object_sha(kind: &str, body: &[u8]) -> sha1_smol::Digest {
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(format!("{kind} {}\0", body.len()).as_bytes());
    hasher.update(body);
    hasher.digest()
}

#[cfg(test)]
mod tests;
