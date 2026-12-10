use super::{
    GitHubInstallRecords, UpdateCommit, commit_update, github_skill_installs_path,
    package_blob_shas, read_configuration, record_install,
};
use crate::skills::{
    SkillDefinitionIdentity, SkillSourceId,
    discovery::{
        GitHubSkillCandidate, GitHubSkillRepositoryId, GitHubSkillUpdate, GitHubSkillUpdateOutcome,
        github::VerifiedSkillPackage,
        install::{InstallTarget, PackageFile, inspect_install_target, install_package},
    },
};
use crate::{Runtime, ShutdownMode};
use hull_core::ContentHash;
use hull_providers::Route;
use hull_store::Store;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tempfile::TempDir;

const OLD_SKILL: &[u8] = b"---\nname: demo\ndescription: Demo\n---\nold";
const NEW_SKILL: &[u8] = b"---\nname: demo\ndescription: Demo\n---\nnew";

#[tokio::test]
async fn local_edits_block_an_update_and_keep_the_users_copy() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("artifacts");
    let directory = installed_skill(&scratch, &artifact_root);
    let edited = b"---\nname: demo\ndescription: Demo\n---\nmy notes";
    fs::write(directory.join("SKILL.md"), edited).unwrap();
    let runtime = Runtime::new(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        artifact_root.clone(),
        Vec::<Route>::new(),
        Vec::new(),
    )
    .unwrap();

    let outcome = runtime
        .update_github_skill(
            identity(&directory),
            GitHubSkillUpdate {
                installed_commit_sha: "a".repeat(40),
                candidate: candidate("e"),
                changes: Vec::new(),
                local_edits: Vec::new(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        outcome,
        GitHubSkillUpdateOutcome::LocalChanges(vec!["SKILL.md".to_owned()])
    );
    assert_eq!(fs::read(directory.join("SKILL.md")).unwrap(), edited);
    assert_eq!(recorded_commit(&artifact_root), "a".repeat(40));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn update_replaces_the_installed_files_and_records_the_new_revision() {
    let scratch = TempDir::new().unwrap();
    let artifact_root = scratch.path().join("artifacts");
    let directory = installed_skill(&scratch, &artifact_root);

    let outcome = commit_update(UpdateCommit {
        installs_path: github_skill_installs_path(&artifact_root),
        lock: Arc::new(Mutex::new(())),
        directory: directory.clone(),
        installed_commit_sha: "a".repeat(40),
        candidate: candidate("e"),
        package: package(&[("SKILL.md", NEW_SKILL), ("references/layout.md", b"layout")]),
    })
    .unwrap();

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

/// Installs the old revision the way Discover does and records it.
fn installed_skill(scratch: &TempDir, artifact_root: &Path) -> PathBuf {
    let root = scratch.path().join("skills");
    fs::create_dir(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let old = package(&[("SKILL.md", OLD_SKILL), ("guide.md", b"guide")]);
    let files = package_blob_shas(&old.files);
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
    record_install(
        &github_skill_installs_path(artifact_root),
        directory.clone(),
        candidate("a"),
        files,
    )
    .unwrap();
    directory
}

fn recorded_commit(artifact_root: &Path) -> String {
    let records: GitHubInstallRecords =
        read_configuration(&github_skill_installs_path(artifact_root)).unwrap();
    records.installs[0].candidate.commit_sha.clone()
}

fn identity(directory: &Path) -> SkillDefinitionIdentity {
    SkillDefinitionIdentity::File {
        source_id: SkillSourceId("user".to_owned()),
        canonical_path: directory.join("SKILL.md"),
    }
}

fn candidate(commit: &str) -> GitHubSkillCandidate {
    GitHubSkillCandidate {
        repository: GitHubSkillRepositoryId {
            owner: "owner".to_owned(),
            repo: "skills".to_owned(),
        },
        commit_sha: commit.repeat(40),
        tree_sha: "b".repeat(40),
        directory_tree_sha: "c".repeat(40),
        skill_path: "skills/demo".to_owned(),
        skill_blob_sha: "d".repeat(40),
        name: "demo".to_owned(),
        description: "Demo".to_owned(),
        file_count: 2,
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
                executable: false,
            })
            .collect(),
    }
}
