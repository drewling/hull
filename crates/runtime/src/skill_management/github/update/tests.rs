use super::{UpdateCommit, commit_update, record_install};
use crate::skill_management::{
    SkillConfiguration,
    storage::{configuration_path, read_configuration},
};
use crate::skills::discovery::{
    GitHubSkillCandidate, GitHubSkillRepositoryId, GitHubSkillUpdateOutcome,
    github::VerifiedSkillPackage,
    install::{InstallTarget, PackageFile, inspect_install_target, install_package},
};
use hull_core::ContentHash;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tempfile::TempDir;

const OLD_SKILL: &[u8] = b"---\nname: demo\ndescription: Demo\n---\nold";
const NEW_SKILL: &[u8] = b"---\nname: demo\ndescription: Demo\n---\nnew";
/// `git write-tree` of the old package below.
const OLD_TREE: &str = "6a96fc83f25fdb9d8958f23626afad92969acdae";

#[test]
fn local_edits_block_an_update_and_keep_the_users_copy() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    let edited = b"---\nname: demo\ndescription: Demo\n---\nmy notes";
    fs::write(directory.join("SKILL.md"), edited).unwrap();

    let outcome = commit_update(update(&artifact_root, &directory)).unwrap();

    assert_eq!(outcome, GitHubSkillUpdateOutcome::LocalChanges);
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), edited);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
}

#[test]
fn update_replaces_the_installed_files_and_records_the_new_revision() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    // Finder metadata is not a local edit.
    fs::write(directory.join(".DS_Store"), b"finder").unwrap();
    #[cfg(windows)]
    assert_eq!(
        super::windows_manifest::package_tree_sha(&update(&artifact_root, &directory).package)
            .unwrap(),
        candidate("e").directory_tree_sha
    );

    let outcome = commit_update(update(&artifact_root, &directory)).unwrap();

    assert_eq!(
        outcome,
        GitHubSkillUpdateOutcome::Updated {
            revision: ContentHash::sha256(NEW_SKILL)
        }
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), NEW_SKILL);
    assert_eq!(
        fs::read(directory.join("references/layout.md")).unwrap(),
        b"layout"
    );
    assert!(!directory.join("guide.md").exists());
    assert_eq!(
        fs::read_dir(directory.parent().unwrap()).unwrap().count(),
        1,
        "the previous copy and staging directory are removed"
    );
    assert_eq!(recorded_commit(&artifact_root), "e".repeat(40));
}

#[cfg(windows)]
#[test]
fn interrupted_switch_recovers_the_recorded_revision_at_every_boundary() {
    for step in [1, 2, 3, 4, 6] {
        let scratch = TempDir::new().unwrap();
        let artifact_root = scratch.path().join("profile/artifacts");
        let directory = installed_skill(&scratch, &artifact_root);
        super::windows_transaction::set_failure_step(step);
        let result = commit_update(update(&artifact_root, &directory));
        super::windows_transaction::set_failure_step(0);
        assert!(result.is_err(), "step {step} did not fail");
        if step == 4 {
            super::windows_transaction::recover_locked(&configuration_path(&artifact_root))
                .unwrap();
        }
        let expected = if step == 4 { NEW_SKILL } else { OLD_SKILL };
        assert_eq!(
            fs::read(directory.join("SKILL.md")).unwrap(),
            expected,
            "step {step}"
        );
        assert_eq!(
            recorded_commit(&artifact_root),
            if step == 4 { "e" } else { "a" }.repeat(40),
            "step {step}"
        );
        assert_eq!(
            fs::read_dir(directory.parent().unwrap()).unwrap().count(),
            1,
            "step {step} left a stage or backup"
        );
    }
}

#[cfg(windows)]
#[test]
fn intent_only_recovery_preserves_an_unbound_stage_name_swap() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    super::windows_transaction::set_failure_step(7);
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    super::windows_transaction::set_failure_step(0);
    let stage = fs::read_dir(directory.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path != &directory)
        .unwrap();
    let moved = stage.with_file_name(format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    ));
    fs::rename(&stage, &moved).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("sentinel"), b"keep swapped stage").unwrap();
    assert!(
        super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).is_err()
    );
    assert_eq!(
        fs::read(stage.join("sentinel")).unwrap(),
        b"keep swapped stage"
    );
    assert!(moved.join("SKILL.md").exists());
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), OLD_SKILL);
}

#[cfg(windows)]
#[test]
fn recovery_preserves_a_backup_edited_after_configuration_publication() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    super::windows_transaction::set_failure_step(4);
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    super::windows_transaction::set_failure_step(0);
    let backup = fs::read_dir(directory.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path != &directory)
        .unwrap();
    fs::write(backup.join("guide.md"), b"user changed backup").unwrap();
    assert!(
        super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).is_err()
    );
    assert_eq!(
        fs::read(backup.join("guide.md")).unwrap(),
        b"user changed backup"
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), NEW_SKILL);
    assert_eq!(recorded_commit(&artifact_root), "e".repeat(40));
}

#[cfg(windows)]
#[test]
fn recovery_refuses_to_discard_an_edited_new_copy_after_interruption() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    super::windows_transaction::set_failure_step(5);
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    super::windows_transaction::set_failure_step(0);
    let edited = b"---\nname: demo\ndescription: Demo\n---\nmy notes after interruption";
    fs::write(directory.join("SKILL.md"), edited).unwrap();
    assert!(
        super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).is_err()
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), edited);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
    assert_eq!(
        fs::read_dir(directory.parent().unwrap()).unwrap().count(),
        2
    );
}

#[cfg(windows)]
#[test]
fn configuration_revision_change_refuses_update_before_staging() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    record_install(
        &configuration_path(&artifact_root),
        directory.clone(),
        candidate("c"),
    )
    .unwrap();
    assert_eq!(
        commit_update(update(&artifact_root, &directory)).unwrap(),
        GitHubSkillUpdateOutcome::Rejected(
            crate::skills::discovery::GitHubSkillInstallIssue::CandidateChanged
        ),
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), OLD_SKILL);
    assert_eq!(
        fs::read_dir(directory.parent().unwrap()).unwrap().count(),
        1
    );
}

#[cfg(windows)]
#[test]
fn update_refuses_a_case_alias_of_the_installed_directory() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    let alias = directory.with_file_name("DEMO");
    fs::rename(&directory, &alias).unwrap();
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    assert_eq!(fs::read(alias.join("SKILL.md")).unwrap(), OLD_SKILL);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
    assert_eq!(fs::read_dir(alias.parent().unwrap()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn restart_finishes_a_partially_deleted_private_backup() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    super::windows_transaction::set_failure_step(9);
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    super::windows_transaction::set_failure_step(0);
    assert_eq!(recorded_commit(&artifact_root), "e".repeat(40));
    super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).unwrap();
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), NEW_SKILL);
    assert_eq!(
        fs::read_dir(directory.parent().unwrap()).unwrap().count(),
        1
    );
}

#[cfg(windows)]
#[test]
fn restart_finishes_a_partially_deleted_rollback_stage() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("profile/artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    super::windows_transaction::set_failure_step(5);
    assert!(commit_update(update(&artifact_root, &directory)).is_err());
    super::windows_transaction::set_failure_step(9);
    assert!(
        super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).is_err()
    );
    super::windows_transaction::set_failure_step(0);
    super::windows_transaction::recover_locked(&configuration_path(&artifact_root)).unwrap();
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), OLD_SKILL);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
    assert_eq!(
        fs::read_dir(directory.parent().unwrap()).unwrap().count(),
        1
    );
}

/// Installs the old revision the way Discover does and records it.
fn installed_skill(scratch: &TempDir, artifact_root: &Path) -> PathBuf {
    let root = scratch.path().join("skills");
    fs::create_dir(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let old = package(&[
        ("SKILL.md", OLD_SKILL),
        ("guide.md", b"guide"),
        ("sub/run.sh", b"x"),
    ]);
    let (root_identity, _) = inspect_install_target(&root, "demo").unwrap();
    let directory = install_package(
        &root,
        &candidate("a"),
        old,
        root_identity,
        InstallTarget::New,
    )
    .unwrap();
    #[cfg(unix)]
    fs::create_dir_all(artifact_root).unwrap();
    #[cfg(windows)]
    let _private_root = hull_store::prepare_data_root(artifact_root.parent().unwrap()).unwrap();
    record_install(
        &configuration_path(artifact_root),
        directory.clone(),
        candidate("a"),
    )
    .unwrap();
    directory
}

fn update(artifact_root: &Path, directory: &Path) -> UpdateCommit {
    UpdateCommit {
        config_path: configuration_path(artifact_root),
        lock: Arc::new(Mutex::new(())),
        directory: directory.to_path_buf(),
        installed_commit_sha: "a".repeat(40),
        candidate: candidate("e"),
        package: package(&[("SKILL.md", NEW_SKILL), ("references/layout.md", b"layout")]),
        #[cfg(windows)]
        old_package: package(&[
            ("SKILL.md", OLD_SKILL),
            ("guide.md", b"guide"),
            ("sub/run.sh", b"x"),
        ]),
    }
}

fn recorded_commit(artifact_root: &Path) -> String {
    let configuration: SkillConfiguration =
        read_configuration(&configuration_path(artifact_root)).unwrap();
    configuration.github_installs[0]
        .candidate
        .commit_sha
        .clone()
}

fn candidate(commit: &str) -> GitHubSkillCandidate {
    GitHubSkillCandidate {
        repository: GitHubSkillRepositoryId {
            owner: "owner".to_owned(),
            repo: "skills".to_owned(),
        },
        commit_sha: commit.repeat(40),
        tree_sha: "b".repeat(40),
        directory_tree_sha: if commit == "a" {
            OLD_TREE.to_owned()
        } else {
            #[cfg(windows)]
            {
                super::windows_manifest::package_tree_sha(&package(&[
                    ("SKILL.md", NEW_SKILL),
                    ("references/layout.md", b"layout"),
                ]))
                .unwrap()
            }
            #[cfg(unix)]
            {
                OLD_TREE.to_owned()
            }
        },
        skill_path: "skills/demo".to_owned(),
        skill_blob_sha: "d".repeat(40),
        name: "demo".to_owned(),
        description: "Demo".to_owned(),
        file_count: 3,
        total_bytes: 0,
    }
}

fn package(files: &[(&str, &[u8])]) -> VerifiedSkillPackage {
    VerifiedSkillPackage {
        files: files
            .iter()
            .map(|(path, bytes)| PackageFile {
                relative_path: (*path).to_owned(),
                bytes: bytes.to_vec(),
                executable: path.ends_with(".sh"),
            })
            .collect(),
    }
}
