//! Updates a skill installed from GitHub only while its files still match the installed revision.

#[cfg(unix)]
use super::super::storage::current_definition_revision;
#[cfg(unix)]
use super::super::storage::write_configuration;
use super::super::{
    Runtime, RuntimeError, SkillConfiguration, configuration_path, storage::read_configuration,
};
#[cfg(unix)]
use super::install::{candidate_target_name, package_install_issue};
#[cfg(unix)]
use crate::skills::discovery::install::InstallTarget;
use crate::skills::{
    SkillDefinitionIdentity,
    discovery::{
        self, GitHubSkillCandidate, GitHubSkillInstallIssue, GitHubSkillInstallation,
        GitHubSkillUpdate, GitHubSkillUpdateCheck, GitHubSkillUpdateOutcome,
        github::{LatestRevision, VerifiedSkillPackage},
    },
};
#[cfg(unix)]
use std::os::unix::{
    ffi::OsStrExt,
    fs::{OpenOptionsExt, PermissionsExt},
};
#[cfg(unix)]
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
};
use std::{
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
    #[cfg(windows)]
    pub(super) old_package: VerifiedSkillPackage,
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
        #[cfg(windows)]
        let old_package =
            match discovery::github::prepare_candidate(installed.candidate.clone()).await {
                Ok(package) => package,
                Err(issue) => return Ok(GitHubSkillUpdateCheck::Failed(issue)),
            };
        #[cfg(windows)]
        let old_tree_sha = installed.candidate.directory_tree_sha.clone();
        let edited = self
            .blocking_call(move || {
                #[cfg(windows)]
                {
                    edited_windows(&installed.path, &old_package, &old_tree_sha)
                }
                #[cfg(unix)]
                {
                    edited(&installed.path, &installed.candidate)
                }
            })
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
                GitHubSkillInstallIssue::CandidateChanged,
            ));
        }
        let package = match discovery::github::prepare_candidate(update.candidate.clone()).await {
            Ok(package) => package,
            Err(issue) => return Ok(GitHubSkillUpdateOutcome::Rejected(issue)),
        };
        #[cfg(windows)]
        let old_package =
            match discovery::github::prepare_candidate(installed.candidate.clone()).await {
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
            #[cfg(windows)]
            old_package,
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
            #[cfg(windows)]
            windows_transaction::recover_locked(&config_path)?;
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
#[cfg(unix)]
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

/// Windows keeps the read and replacement under the private file lock across processes.
#[cfg(windows)]
pub(super) fn record_install(
    config_path: &Path,
    path: PathBuf,
    candidate: GitHubSkillCandidate,
) -> Result<(), RuntimeError> {
    super::super::storage::mutate_configuration::<SkillConfiguration, _, _>(
        config_path,
        |configuration| {
            configuration
                .github_installs
                .retain(|install| install.path != path);
            configuration.github_installs.push(GitHubSkillInstallation {
                path,
                candidate,
                installed_at: jiff::Timestamp::now(),
            });
            Ok(((), true))
        },
    )
}

#[cfg(windows)]
pub(super) fn commit_update(
    commit: UpdateCommit,
) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
    let lock = Arc::clone(&commit.lock);
    let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
    windows_transaction::commit(commit)
}

#[cfg(unix)]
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
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    }
    #[cfg(windows)]
    let has_edits = edited_windows(
        &commit.directory,
        &commit.old_package,
        &installed.candidate.directory_tree_sha,
    )?;
    #[cfg(unix)]
    let has_edits = edited(&commit.directory, &installed.candidate)?;
    if has_edits {
        return Ok(GitHubSkillUpdateOutcome::LocalChanges);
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
#[cfg(unix)]
fn edited(directory: &Path, installed: &GitHubSkillCandidate) -> Result<bool, RuntimeError> {
    let tree = git_tree_sha(directory)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(directory.to_path_buf()))?;
    Ok(tree.is_none_or(|sha| sha.to_string() != installed.directory_tree_sha))
}

/// The Git tree object ID of a directory, or `None` when Git would not record it because it is empty.
#[cfg(unix)]
fn git_tree_sha(directory: &Path) -> io::Result<Option<sha1_smol::Digest>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().as_bytes().to_vec();
        if name == FINDER_METADATA {
            continue;
        }
        let file_type = entry.file_type()?;
        let (mode, sha) = if file_type.is_dir() {
            match git_tree_sha(&entry.path())? {
                Some(sha) => ("40000", sha.bytes()),
                None => continue,
            }
        } else if file_type.is_file() {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(entry.path())?;
            let executable = file.metadata()?.permissions().mode() & 0o111 != 0;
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

#[cfg(windows)]
#[path = "update/windows_manifest.rs"]
mod windows_manifest;
#[cfg(windows)]
use windows_manifest::edited_windows;
#[cfg(windows)]
#[path = "update/windows_transaction.rs"]
mod windows_transaction;

fn git_object_sha(kind: &str, body: &[u8]) -> sha1_smol::Digest {
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(format!("{kind} {}\0", body.len()).as_bytes());
    hasher.update(body);
    hasher.digest()
}

#[cfg(test)]
mod tests;
