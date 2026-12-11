use super::{
    DirectoryIdentity, InstallTarget, PackageFile, PackageInstallError, VerifiedSkillPackage,
    inspect_install_target, install_package,
};
use crate::skills::discovery::{GitHubSkillCandidate, GitHubSkillRepositoryId};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{fs, path::Path};

#[test]
fn staged_install_is_atomic_and_existing_package_is_never_replaced()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let root_path = scratch.path().join("skills");
    fs::create_dir(&root_path)?;
    let root = fs::canonicalize(root_path)?;
    let candidate = candidate();
    let original = b"---\nname: demo\ndescription: Demo\n---\noriginal";
    let installed_path = root.join("demo-skill");
    let root_identity = root_identity(&root)?;

    assert_eq!(
        install_package(
            &root,
            &candidate,
            package(original),
            root_identity,
            InstallTarget::New
        ),
        Ok(installed_path.clone())
    );
    assert_eq!(fs::read(installed_path.join("SKILL.md"))?, original);
    assert_eq!(
        fs::read(installed_path.join("resources/guide.md"))?,
        b"guide"
    );
    assert_eq!(fs::read_dir(&root)?.count(), 1);

    let replacement = b"---\nname: demo\ndescription: Demo\n---\nreplacement";
    assert_eq!(
        install_package(
            &root,
            &candidate,
            package(replacement),
            root_identity,
            InstallTarget::New
        ),
        Err(PackageInstallError::Conflict)
    );
    assert_eq!(fs::read(installed_path.join("SKILL.md"))?, original);
    assert_eq!(fs::read_dir(&root)?.count(), 1);
    Ok(())
}

#[test]
fn failed_staging_cleans_only_its_private_temporary_directory()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let root_path = scratch.path().join("skills");
    fs::create_dir(&root_path)?;
    let root = fs::canonicalize(root_path)?;
    let root_identity = root_identity(&root)?;
    let outside = scratch.path().join("outside");
    let mut invalid_package = package(b"skill");
    invalid_package.files.push(PackageFile {
        relative_path: "../outside".into(),
        bytes: b"must not escape".to_vec(),
        executable: false,
    });

    assert_eq!(
        install_package(
            &root,
            &candidate(),
            invalid_package,
            root_identity,
            InstallTarget::New
        ),
        Err(PackageInstallError::UnsafePackage)
    );
    assert!(!outside.exists());
    assert_eq!(fs::read_dir(&root)?.count(), 0);
    Ok(())
}

#[test]
fn replacing_the_previewed_root_is_rejected_before_staging()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("skills");
    fs::create_dir(&root)?;
    let root = fs::canonicalize(root)?;
    let root_identity = root_identity(&root)?;
    let moved_root = scratch.path().join("moved-skills");
    fs::rename(&root, &moved_root)?;
    fs::create_dir(&root)?;

    assert_eq!(
        install_package(
            &root,
            &candidate(),
            package(b"skill"),
            root_identity,
            InstallTarget::New
        ),
        Err(PackageInstallError::DestinationChanged)
    );
    assert_eq!(fs::read_dir(&root)?.count(), 0);
    assert_eq!(fs::read_dir(moved_root)?.count(), 0);
    Ok(())
}

#[test]
#[cfg(unix)]
fn destination_and_target_symlinks_are_not_followed() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let real_root = scratch.path().join("real-skills");
    fs::create_dir(&real_root)?;
    let real_root = fs::canonicalize(real_root)?;
    let root_identity = root_identity(&real_root)?;
    let linked_root = scratch.path().join("linked-skills");
    symlink(&real_root, &linked_root)?;
    assert_eq!(
        install_package(
            &linked_root,
            &candidate(),
            package(b"skill"),
            root_identity,
            InstallTarget::New
        ),
        Err(PackageInstallError::DestinationChanged)
    );
    assert_eq!(fs::read_dir(&real_root)?.count(), 0);

    let outside = scratch.path().join("outside");
    fs::create_dir(&outside)?;
    let sentinel = outside.join("sentinel");
    fs::write(&sentinel, b"preserve")?;
    let target = real_root.join("demo-skill");
    symlink(&outside, &target)?;
    assert_eq!(
        install_package(
            &real_root,
            &candidate(),
            package(b"skill"),
            root_identity,
            InstallTarget::New
        ),
        Err(PackageInstallError::Conflict)
    );
    assert!(fs::symlink_metadata(&target)?.file_type().is_symlink());
    assert_eq!(fs::read(sentinel)?, b"preserve");
    Ok(())
}

#[test]
#[cfg(windows)]
fn windows_aliases_cannot_publish_or_leave_a_partial_package() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = fs::canonicalize(scratch.path())?;
    let identity = root_identity(&root)?;
    for path in [
        "resources/COM1.txt",
        "resources/name. ",
        "resources/GUIDE.md",
    ] {
        let mut invalid = package(b"skill");
        invalid.files.push(PackageFile {
            relative_path: path.into(),
            bytes: b"preserve the whole-package boundary".to_vec(),
            executable: false,
        });
        assert_eq!(
            install_package(&root, &candidate(), invalid, identity, InstallTarget::New),
            Err(PackageInstallError::UnsafePackage),
            "{path}",
        );
        assert_eq!(fs::read_dir(&root)?.count(), 0);
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn publication_refuses_a_case_alias_created_after_staging() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = fs::canonicalize(scratch.path())?;
    let destination = super::Destination::open(&root).unwrap();
    let mut stage = super::StagingDirectory::new(&destination.root).unwrap();
    for file in package(b"skill").files {
        stage.write_file(&file).unwrap();
    }
    let raced_target = root.join("DEMO-SKILL");
    fs::create_dir(&raced_target)?;
    fs::write(raced_target.join("sentinel"), b"keep the concurrent entry")?;
    assert_eq!(
        stage.publish("demo-skill"),
        Err(PackageInstallError::Conflict)
    );
    drop(stage);
    assert_eq!(
        fs::read(raced_target.join("sentinel"))?,
        b"keep the concurrent entry"
    );
    assert_eq!(fs::read_dir(root)?.count(), 1);
    Ok(())
}

#[test]
#[cfg(windows)]
fn replacement_rename_requires_exact_name_and_pinned_file_id() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = fs::canonicalize(scratch.path())?;
    fs::create_dir(root.join("demo-skill"))?;
    fs::create_dir(root.join("other"))?;
    let destination = super::Destination::open(&root).unwrap();
    let old_id = super::identity_of_directory(destination.root(), "demo-skill").unwrap();
    let wrong_id = super::identity_of_directory(destination.root(), "other").unwrap();
    let backup = format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    );
    assert_eq!(
        super::rename_matching_directory(destination.root(), "DEMO-SKILL", &backup, old_id),
        Err(PackageInstallError::DestinationChanged)
    );
    assert_eq!(
        super::rename_matching_directory(destination.root(), "demo-skill", &backup, wrong_id),
        Err(PackageInstallError::DestinationChanged)
    );
    assert!(root.join("demo-skill").is_dir());
    assert!(!root.join(&backup).exists());
    Ok(())
}

#[test]
#[cfg(windows)]
fn replacement_staging_rejects_a_swapped_root() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("skills");
    fs::create_dir(&root)?;
    let root = fs::canonicalize(root)?;
    let identity = root_identity(&root)?;
    fs::rename(&root, scratch.path().join("moved"))?;
    fs::create_dir(&root)?;
    let stage = format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    );
    assert!(matches!(
        super::prepare_replacement(&root, &candidate(), &package(b"skill"), identity, &stage),
        Err(PackageInstallError::DestinationChanged)
    ));
    Ok(())
}

#[test]
#[cfg(windows)]
fn replacement_refuses_a_reparse_target_and_malformed_private_names() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("skills");
    let outside = scratch.path().join("outside");
    fs::create_dir(&root)?;
    fs::create_dir(&outside)?;
    let root = fs::canonicalize(root)?;
    let destination = super::Destination::open(&root).unwrap();
    assert!(!super::valid_private_transaction_name(
        ".hull-skill-install-not-a-uuid"
    ));
    assert!(!super::valid_private_transaction_name(
        ".hull-skill-install-00000000-0000-0000-0000-000000000000."
    ));
    let target = scratch.path().join("skills/demo-skill");
    let linked = match std::os::windows::fs::symlink_dir(&outside, &target) {
        Ok(()) => true,
        Err(error) if error.raw_os_error() == Some(1314) => std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&target)
            .arg(&outside)
            .output()?
            .status
            .success(),
        Err(error) => return Err(error),
    };
    if linked {
        assert!(super::identity_of_directory(destination.root(), "demo-skill").is_err());
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn private_root_deletion_stays_bound_to_the_checked_directory() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = fs::canonicalize(scratch.path())?;
    let leaf = format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    );
    let moved = format!(
        "{}{}",
        crate::skills::RESERVED_STAGING_DIRECTORY_PREFIX,
        uuid::Uuid::now_v7()
    );
    fs::create_dir(root.join(&leaf))?;
    let destination = super::Destination::open(&root).unwrap();
    let id = super::identity_of_directory(destination.root(), &leaf).unwrap();
    let deleted = super::delete_matching_empty_private_directory_with_hook(
        destination.root(),
        &leaf,
        id,
        || {
            fs::rename(root.join(&leaf), root.join(&moved)).unwrap();
            fs::create_dir(root.join(&leaf)).unwrap();
            fs::write(root.join(&leaf).join("sentinel"), b"keep swapped directory").unwrap();
        },
    );
    assert!(deleted.is_ok(), "{deleted:?}");
    assert_eq!(
        fs::read(root.join(&leaf).join("sentinel"))?,
        b"keep swapped directory"
    );
    assert!(!root.join(&moved).exists());
    Ok(())
}

fn root_identity(path: &Path) -> Result<DirectoryIdentity, std::io::Error> {
    inspect_install_target(path, "demo-skill")
        .map(|(identity, _)| identity)
        .map_err(|error| {
            std::io::Error::other(format!("fixture destination inspection failed: {error:?}"))
        })
}

fn candidate() -> GitHubSkillCandidate {
    GitHubSkillCandidate {
        repository: GitHubSkillRepositoryId {
            owner: "example".into(),
            repo: "skills".into(),
        },
        commit_sha: "0".repeat(40),
        tree_sha: "1".repeat(40),
        directory_tree_sha: "2".repeat(40),
        skill_path: "collection/demo-skill".into(),
        skill_blob_sha: "3".repeat(40),
        name: "demo".into(),
        description: "Demo skill".into(),
        file_count: 2,
        total_bytes: 10,
    }
}

fn package(skill: &[u8]) -> VerifiedSkillPackage {
    VerifiedSkillPackage {
        files: vec![
            PackageFile {
                relative_path: "SKILL.md".into(),
                bytes: skill.to_vec(),
                executable: false,
            },
            PackageFile {
                relative_path: "resources/guide.md".into(),
                bytes: b"guide".to_vec(),
                executable: false,
            },
        ],
    }
}
