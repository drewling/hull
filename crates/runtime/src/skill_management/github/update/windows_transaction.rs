//! Recoverable directory replacement for Windows GitHub skill updates.

use super::{
    UpdateCommit,
    windows_manifest::{
        ManifestFile, edited_windows, edited_windows_dir, manifest, matches_manifest,
        matches_manifest_subset,
    },
};
use crate::{
    RuntimeError,
    project_root::windows::{
        discard_unpublished_entry, open_directory, publish_new_entry, reject_reparse,
    },
    skill_management::SkillConfiguration,
    skills::discovery::{
        GitHubSkillInstallIssue, GitHubSkillInstallation, GitHubSkillUpdateOutcome,
        install::{self, Destination, DirectoryIdentity, PackageInstallError},
    },
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions as CapOpenOptions, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    SYNCHRONIZE,
};

#[cfg(test)]
thread_local! { static FAIL_AT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(super) fn set_failure_step(step: u8) {
    FAIL_AT.with(|cell| cell.set(step));
}

fn failure_step(step: u8) -> Result<(), RuntimeError> {
    #[cfg(test)]
    if FAIL_AT.with(|cell| cell.get() == step) {
        return Err(RuntimeError::SkillConfigurationIo(io::Error::new(
            io::ErrorKind::Other,
            format!("injected skill update failure at step {step}"),
        )));
    }
    #[cfg(not(test))]
    let _ = step;
    Ok(())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Journal {
    directory: PathBuf,
    old_commit: String,
    new_commit: String,
    old_tree: String,
    new_tree: String,
    stage: String,
    backup: String,
    root_id: DirectoryIdentity,
    old_id: DirectoryIdentity,
    new_id: Option<DirectoryIdentity>,
    old_files: Vec<ManifestFile>,
    new_files: Vec<ManifestFile>,
}

fn journal_path(config_path: &Path, directory: &Path) -> PathBuf {
    let digest = sha1_smol::Sha1::from(directory.to_string_lossy().as_bytes()).digest();
    config_path
        .parent()
        .unwrap_or(config_path)
        .join(format!(".hull-skill-update-{digest}.json"))
}

fn ready_path(intent_path: &Path) -> PathBuf {
    intent_path.with_extension("ready.json")
}
fn temporary_journal_path(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

fn journal_error(error: io::Error) -> RuntimeError {
    RuntimeError::SkillConfigurationIo(error)
}
fn install_error(error: PackageInstallError) -> RuntimeError {
    RuntimeError::SkillConfigurationIo(io::Error::new(
        io::ErrorKind::Other,
        format!("skill update transaction: {error:?}"),
    ))
}

fn write_journal(path: &Path, journal: &Journal) -> Result<(), RuntimeError> {
    let bytes = serde_json::to_vec(journal).map_err(|_| RuntimeError::SkillConfigurationInvalid)?;
    let temporary = temporary_journal_path(path);
    let mut file = OpenOptions::new()
        .write(true)
        .read(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&temporary)
        .map_err(journal_error)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = discard_unpublished_entry(&file);
        return Err(journal_error(error));
    }
    let leaf = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(RuntimeError::SkillConfigurationInvalid)?;
    if let Err(error) = publish_new_entry(&file, leaf) {
        let _ = discard_unpublished_entry(&file);
        return Err(journal_error(error));
    }
    file.sync_all().map_err(journal_error)
}

fn cleanup_temporary_journal(path: &Path) -> Result<(), RuntimeError> {
    let temporary = temporary_journal_path(path);
    let file = match OpenOptions::new()
        .read(true)
        .access_mode(FILE_GENERIC_READ | DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&temporary)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(journal_error(error)),
    };
    if !reject_reparse(file.metadata().map_err(journal_error)?)
        .map_err(journal_error)?
        .is_file()
    {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    discard_unpublished_entry(&file).map_err(journal_error)
}

fn remove_journal(path: &Path) -> Result<(), RuntimeError> {
    let file = match OpenOptions::new()
        .read(true)
        .access_mode(FILE_GENERIC_READ | DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(journal_error(error)),
    };
    if !reject_reparse(file.metadata().map_err(journal_error)?)
        .map_err(journal_error)?
        .is_file()
    {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    discard_unpublished_entry(&file).map_err(journal_error)
}

fn read_journal(path: &Path) -> Result<Option<Journal>, RuntimeError> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(journal_error(error)),
    };
    let metadata =
        crate::project_root::windows::reject_reparse(file.metadata().map_err(journal_error)?)
            .map_err(journal_error)?;
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(journal_error)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| RuntimeError::SkillConfigurationInvalid)
}

pub(super) fn recover_locked(config_path: &Path) -> Result<(), RuntimeError> {
    super::super::super::storage::mutate_configuration::<SkillConfiguration, _, _>(
        config_path,
        |configuration| {
            recover(config_path, configuration)?;
            Ok(((), false))
        },
    )
}

fn entry_id(root: &Destination, leaf: &str) -> Result<Option<DirectoryIdentity>, RuntimeError> {
    match install::identity_of_directory(root.root(), leaf) {
        Ok(id) => Ok(Some(id)),
        Err(PackageInstallError::DestinationChanged) => match root.root().symlink_metadata(leaf) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            _ => Err(install_error(PackageInstallError::DestinationChanged)),
        },
        Err(error) => Err(install_error(error)),
    }
}

fn expect_id(
    root: &Destination,
    leaf: &str,
    expected: DirectoryIdentity,
) -> Result<bool, RuntimeError> {
    Ok(entry_id(root, leaf)? == Some(expected))
}

/// Delete only the journaled files through read-only, delete-capable handles.
/// Extra entries make a directory removal fail and leave the journal for inspection.
fn retire_private_copy(
    root: &Destination,
    root_path: &Path,
    leaf: &str,
    id: DirectoryIdentity,
    files: &[ManifestFile],
) -> Result<(), RuntimeError> {
    if !install::valid_private_transaction_name(leaf) || !expect_id(root, leaf, id)? {
        return Err(install_error(PackageInstallError::DestinationChanged));
    }
    if !matches_manifest_subset(&root_path.join(leaf), files)? {
        return Err(install_error(PackageInstallError::DestinationChanged));
    }
    let private = open_directory(root.root(), Path::new(leaf), false).map_err(journal_error)?;
    let mut opened = Vec::with_capacity(files.len());
    for item in files {
        if !crate::skills::discovery::github::safe_git_path(&item.path) {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let parts = item.path.split('/').collect::<Vec<_>>();
        if parts
            .iter()
            .any(|part| !crate::project_root::windows::valid_file_component(part))
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let mut parent = private.try_clone().map_err(journal_error)?;
        let mut missing_parent = false;
        for part in &parts[..parts.len() - 1] {
            match open_directory(&parent, Path::new(part), false) {
                Ok(next) => parent = next,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    missing_parent = true;
                    break;
                }
                Err(error) => return Err(journal_error(error)),
            }
        }
        if missing_parent {
            continue;
        }
        let name = parts[parts.len() - 1];
        if !parent
            .entries()
            .map_err(journal_error)?
            .any(|entry| entry.is_ok_and(|entry| entry.file_name() == name))
        {
            continue;
        }
        let mut options = CapOpenOptions::new();
        options
            .read(true)
            .follow(FollowSymlinks::No)
            .access_mode(FILE_GENERIC_READ | FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ);
        let mut file = parent
            .open_with(name, &options)
            .map_err(journal_error)?
            .into_std();
        let metadata =
            reject_reparse(file.metadata().map_err(journal_error)?).map_err(journal_error)?;
        if !metadata.is_file() || metadata.len() != item.size {
            return Err(install_error(PackageInstallError::DestinationChanged));
        }
        let mut digest = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(journal_error)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        if <[u8; 32]>::from(digest.finalize()) != item.sha256 {
            return Err(install_error(PackageInstallError::DestinationChanged));
        }
        opened.push(file);
    }
    let mut metadata_dirs = std::collections::HashSet::from([String::new()]);
    for item in files {
        let parts = item.path.split('/').collect::<Vec<_>>();
        for count in 1..parts.len() {
            metadata_dirs.insert(parts[..count].join("/"));
        }
    }
    for path in metadata_dirs {
        let mut parent = private.try_clone().map_err(journal_error)?;
        if !path.is_empty() {
            let mut missing_parent = false;
            for part in path.split('/') {
                match open_directory(&parent, Path::new(part), false) {
                    Ok(next) => parent = next,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        missing_parent = true;
                        break;
                    }
                    Err(error) => return Err(journal_error(error)),
                }
            }
            if missing_parent {
                continue;
            }
        }
        match parent.symlink_metadata(".DS_Store") {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(journal_error(error)),
            Ok(_) => {}
        }
        let mut options = CapOpenOptions::new();
        options
            .read(true)
            .follow(FollowSymlinks::No)
            .access_mode(FILE_GENERIC_READ | FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ);
        let file = parent
            .open_with(".DS_Store", &options)
            .map_err(journal_error)?
            .into_std();
        if !reject_reparse(file.metadata().map_err(journal_error)?)
            .map_err(journal_error)?
            .is_file()
        {
            return Err(install_error(PackageInstallError::DestinationChanged));
        }
        opened.push(file);
    }
    for (index, file) in opened.iter().enumerate() {
        discard_unpublished_entry(file).map_err(journal_error)?;
        if index == 0 {
            failure_step(9)?;
        }
    }
    drop(opened);
    let mut directories = files
        .iter()
        .flat_map(|item| {
            let parts = item.path.split('/').collect::<Vec<_>>();
            (1..parts.len()).map(move |count| parts[..count].join("/"))
        })
        .collect::<Vec<_>>();
    directories.sort_by(|left, right| {
        right
            .matches('/')
            .count()
            .cmp(&left.matches('/').count())
            .then_with(|| left.cmp(right))
    });
    directories.dedup();
    for path in directories {
        match private.remove_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(journal_error(io::Error::new(
                    error.kind(),
                    format!("remove private subdirectory {path}: {error}"),
                )));
            }
        }
    }
    drop(private);
    if !expect_id(root, leaf, id)? {
        return Err(install_error(PackageInstallError::DestinationChanged));
    }
    install::delete_matching_empty_private_directory(root.root(), leaf, id).map_err(install_error)
}

pub(super) fn recover(
    config_path: &Path,
    configuration: &SkillConfiguration,
) -> Result<(), RuntimeError> {
    for installed in &configuration.github_installs {
        let path = journal_path(config_path, &installed.path);
        let ready = ready_path(&path);
        cleanup_temporary_journal(&path)?;
        cleanup_temporary_journal(&ready)?;
        let ready_journal = read_journal(&ready)?;
        let intent_journal = read_journal(&path)?;
        if let Some(ready_journal) = &ready_journal {
            if ready_journal.new_id.is_none() {
                return Err(RuntimeError::SkillConfigurationInvalid);
            }
            if let Some(intent_journal) = &intent_journal {
                let mut expected_intent = ready_journal.clone();
                expected_intent.new_id = None;
                if &expected_intent != intent_journal {
                    return Err(RuntimeError::SkillConfigurationInvalid);
                }
            }
        } else if intent_journal
            .as_ref()
            .is_some_and(|journal| journal.new_id.is_some())
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let Some(journal) = ready_journal.or(intent_journal) else {
            continue;
        };
        if journal.directory != installed.path
            || journal.stage == journal.backup
            || journal.stage
                == installed
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            || journal.backup
                == installed
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            || !install::valid_private_transaction_name(&journal.stage)
            || !install::valid_private_transaction_name(&journal.backup)
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let root_path = installed
            .path
            .parent()
            .ok_or(RuntimeError::SkillConfigurationInvalid)?;
        let root = Destination::open(root_path).map_err(install_error)?;
        if root.identity() != journal.root_id {
            return Err(install_error(PackageInstallError::DestinationChanged));
        }
        let target = installed
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(RuntimeError::SkillConfigurationInvalid)?;
        let old_recorded = installed.candidate.commit_sha == journal.old_commit;
        let new_recorded = installed.candidate.commit_sha == journal.new_commit;
        if journal.old_commit == journal.new_commit
            || (!old_recorded && !new_recorded)
            || (old_recorded && installed.candidate.directory_tree_sha != journal.old_tree)
            || (new_recorded && installed.candidate.directory_tree_sha != journal.new_tree)
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let target_id = entry_id(&root, target)?;
        let backup_id = entry_id(&root, &journal.backup)?;
        let stage_id = entry_id(&root, &journal.stage)?;
        let Some(new_id) = journal.new_id else {
            if !old_recorded || target_id != Some(journal.old_id) || backup_id.is_some() {
                return Err(install_error(PackageInstallError::DestinationChanged));
            }
            if stage_id.is_some() {
                // The intent names a stage but has no persisted stage ID yet.
                // Preserve an unbound entry for inspection rather than deleting by name.
                return Err(install_error(PackageInstallError::DestinationChanged));
            }
            remove_journal(&path)?;
            continue;
        };
        if old_recorded {
            match (target_id, backup_id, stage_id) {
                (Some(old), None, Some(new)) if old == journal.old_id && new == new_id => {}
                (Some(old), None, None) if old == journal.old_id => {}
                (None, Some(old), Some(new)) if old == journal.old_id && new == new_id => {
                    if !matches_manifest(&root_path.join(&journal.backup), &journal.old_files)? {
                        return Err(install_error(PackageInstallError::DestinationChanged));
                    }
                    install::rename_matching_directory(
                        root.root(),
                        &journal.backup,
                        target,
                        journal.old_id,
                    )
                    .map_err(install_error)?;
                }
                (Some(new), Some(old), None) if old == journal.old_id && new == new_id => {
                    if !matches_manifest(&root_path.join(target), &journal.new_files)?
                        || !matches_manifest(&root_path.join(&journal.backup), &journal.old_files)?
                    {
                        return Err(install_error(PackageInstallError::DestinationChanged));
                    }
                    install::rename_matching_directory(root.root(), target, &journal.stage, new_id)
                        .map_err(install_error)?;
                    install::rename_matching_directory(
                        root.root(),
                        &journal.backup,
                        target,
                        journal.old_id,
                    )
                    .map_err(install_error)?;
                }
                _ => return Err(install_error(PackageInstallError::DestinationChanged)),
            }
            // A failed or interrupted transaction leaves only the private stage to retire.
            if expect_id(&root, &journal.stage, new_id)? {
                retire_private_copy(&root, root_path, &journal.stage, new_id, &journal.new_files)?;
            }
        } else {
            if target_id != Some(new_id)
                || (backup_id.is_some() && backup_id != Some(journal.old_id))
                || stage_id.is_some()
            {
                return Err(install_error(PackageInstallError::DestinationChanged));
            }
            if backup_id.is_some() {
                retire_private_copy(
                    &root,
                    root_path,
                    &journal.backup,
                    journal.old_id,
                    &journal.old_files,
                )?;
            }
        }
        remove_journal(&path)?;
        remove_journal(&ready)?;
    }
    Ok(())
}

pub(super) fn commit(commit: UpdateCommit) -> Result<GitHubSkillUpdateOutcome, RuntimeError> {
    let config_path = commit.config_path.clone();
    let directory = commit.directory.clone();
    let new_tree = commit.candidate.directory_tree_sha.clone();
    let result = super::super::super::storage::mutate_configuration::<SkillConfiguration, _, _>(
        &config_path,
        |configuration| {
            recover(&config_path, configuration)?;
            let Some(installed) = configuration
                .github_installs
                .iter()
                .find(|item| item.path == directory)
            else {
                return Err(RuntimeError::SkillDefinitionUnavailable);
            };
            if installed.candidate.commit_sha != commit.installed_commit_sha
                || installed.candidate.repository != commit.candidate.repository
                || installed.candidate.skill_path != commit.candidate.skill_path
                || installed.candidate.commit_sha == commit.candidate.commit_sha
            {
                return Ok((
                    GitHubSkillUpdateOutcome::Rejected(GitHubSkillInstallIssue::CandidateChanged),
                    false,
                ));
            }
            let root_path = directory
                .parent()
                .ok_or(RuntimeError::SkillConfigurationInvalid)?;
            let target = directory
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(RuntimeError::SkillConfigurationInvalid)?;
            let (root_id, present) =
                install::inspect_install_target(root_path, target).map_err(install_error)?;
            if !present {
                return Ok((
                    GitHubSkillUpdateOutcome::Rejected(GitHubSkillInstallIssue::DestinationChanged),
                    false,
                ));
            }
            let pinned_root = Destination::open(root_path).map_err(install_error)?;
            if pinned_root.identity() != root_id {
                return Err(install_error(PackageInstallError::DestinationChanged));
            }
            let pinned_target_id = install::identity_of_directory(pinned_root.root(), target)
                .map_err(install_error)?;
            if edited_windows(
                &directory,
                &commit.old_package,
                &installed.candidate.directory_tree_sha,
            )? {
                return Ok((GitHubSkillUpdateOutcome::LocalChanges, false));
            }
            let stage = format!(
                "{}{}",
                crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
                uuid::Uuid::now_v7()
            );
            let backup = format!(
                "{}{}",
                crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
                uuid::Uuid::now_v7()
            );
            let journal = Journal {
                directory: directory.clone(),
                old_commit: installed.candidate.commit_sha.clone(),
                new_commit: commit.candidate.commit_sha.clone(),
                old_tree: installed.candidate.directory_tree_sha.clone(),
                new_tree: new_tree.clone(),
                stage: stage.clone(),
                backup: backup.clone(),
                root_id,
                old_id: pinned_target_id,
                new_id: None,
                old_files: manifest(&commit.old_package),
                new_files: manifest(&commit.package),
            };
            let intent = journal_path(&config_path, &directory);
            write_journal(&intent, &journal)?;
            failure_step(6)?;
            let mut staged = install::prepare_replacement(
                root_path,
                &commit.candidate,
                &commit.package,
                root_id,
                &stage,
            )
            .map_err(install_error)?;
            if staged.old_identity() != pinned_target_id {
                return Err(install_error(PackageInstallError::DestinationChanged));
            }
            let stage_path = root_path.join(staged.stage_leaf());
            if edited_windows_dir(staged.stage_dir(), &commit.package, &new_tree, &stage_path)? {
                return Err(RuntimeError::SkillConfigurationInvalid);
            }
            if edited_windows(
                &directory,
                &commit.old_package,
                &installed.candidate.directory_tree_sha,
            )? {
                return Ok((GitHubSkillUpdateOutcome::LocalChanges, false));
            }
            #[cfg(test)]
            if FAIL_AT.with(|cell| cell.get() == 7) {
                staged.arm_recovery();
                failure_step(7)?;
            }
            #[cfg(test)]
            if FAIL_AT.with(|cell| cell.get() == 8) {
                let mut options = CapOpenOptions::new();
                options
                    .write(true)
                    .truncate(true)
                    .follow(FollowSymlinks::No);
                let mut file = staged
                    .stage_dir()
                    .open_with("SKILL.md", &options)
                    .map_err(journal_error)?;
                file.write_all(b"partial").map_err(journal_error)?;
                file.sync_all().map_err(journal_error)?;
                drop(file);
                staged.arm_recovery();
                failure_step(8)?;
            }
            let ready = Journal {
                new_id: Some(staged.new_identity()),
                ..journal
            };
            write_journal(&ready_path(&intent), &ready)?;
            staged.arm_recovery();
            failure_step(1)?;
            staged.retire_old(&backup).map_err(install_error)?;
            failure_step(2)?;
            staged.activate_new().map_err(install_error)?;
            drop(staged);
            failure_step(3)?;
            failure_step(5)?;
            configuration
                .github_installs
                .retain(|item| item.path != directory);
            configuration.github_installs.push(GitHubSkillInstallation {
                path: directory.clone(),
                candidate: commit.candidate,
                installed_at: jiff::Timestamp::now(),
            });
            let revision = super::super::super::storage::current_definition_revision(
                &directory.join("SKILL.md"),
            )?;
            Ok((GitHubSkillUpdateOutcome::Updated { revision }, true))
        },
    );
    // A test interruption here models a process exit after configuration publication.
    failure_step(4)?;
    #[cfg(test)]
    if FAIL_AT.with(|cell| cell.get() == 5) {
        return result;
    }
    // The journal is authoritative if the configuration write failed or the process stopped.
    super::super::super::storage::mutate_configuration::<SkillConfiguration, _, _>(
        &config_path,
        |configuration| {
            recover(&config_path, configuration)?;
            Ok(((), false))
        },
    )?;
    result
}
