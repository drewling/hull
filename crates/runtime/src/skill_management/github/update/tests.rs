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
#[cfg(target_os = "macos")]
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
    let artifact_root = scratch.path().join("artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    let edited = b"---\nname: demo\ndescription: Demo\n---\nmy notes";
    fs::write(directory.join("SKILL.md"), edited).unwrap();

    let outcome = commit_update(update(&artifact_root, &directory)).unwrap();

    assert_eq!(outcome, GitHubSkillUpdateOutcome::LocalChanges);
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), edited);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
}

#[test]
#[cfg(target_os = "macos")]
fn update_replaces_the_installed_files_and_records_the_new_revision() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    // Finder metadata is not a local edit.
    fs::write(directory.join(".DS_Store"), b"finder").unwrap();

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

#[test]
#[cfg(windows)]
fn update_reports_unsupported_on_windows_without_changing_the_installed_skill() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("artifacts");
    let directory = installed_skill(&scratch, &artifact_root);

    assert_eq!(
        commit_update(update(&artifact_root, &directory)).unwrap(),
        GitHubSkillUpdateOutcome::Rejected(
            crate::skills::discovery::GitHubSkillIssue::AtomicNoReplaceUnsupported
        )
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), OLD_SKILL);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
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
    fs::create_dir_all(artifact_root).unwrap();
    let candidate = candidate("a");
    #[cfg(windows)]
    let candidate = GitHubSkillCandidate {
        directory_tree_sha: super::git_tree_sha(&directory)
            .unwrap()
            .unwrap()
            .to_string(),
        ..candidate
    };
    record_install(
        &configuration_path(artifact_root),
        directory.clone(),
        candidate,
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
        directory_tree_sha: OLD_TREE.to_owned(),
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
