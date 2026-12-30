use hull_core::ProjectId;
use hull_runtime::{
    Runtime, ShutdownMode, SkillSourceKind, SkillSourceScope,
    skills::discovery::{
        GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallOutcome,
        GitHubSkillInstallPreviewOutcome, GitHubSkillIssue, GitHubSkillRepositoryId,
    },
};
use std::{fs, path::Path};
use tempfile::TempDir;

fn write_skill(root: &Path, name: &str, description: &str, body: &str) -> std::path::PathBuf {
    let skill = root.join(name).join("SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(
        &skill,
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}"),
    )
    .unwrap();
    skill
}

async fn project(runtime: &Runtime, directory: &TempDir) -> ProjectId {
    fs::create_dir_all(directory.path().join("project")).unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(
            project,
            "Skills fixture".into(),
            directory.path().join("project"),
        )
        .await
        .unwrap();
    project
}
#[tokio::test]
async fn fixed_skill_roots_and_builtins_are_not_mutable() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let repository = scratch.path().join("project/repo");
    fs::create_dir_all(repository.join(".git")).unwrap();
    write_skill(
        &repository.join(".agents/skills"),
        "nested",
        "Nested",
        "body",
    );
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(
        snapshot
            .definitions
            .iter()
            .any(|skill| skill.name == "nested")
    );
    assert!(
        snapshot
            .sources
            .iter()
            .filter(|source| source.kind == SkillSourceKind::Fixed)
            .all(|source| !source.can_unregister)
    );
    assert!(
        snapshot
            .definitions
            .iter()
            .filter(|definition| definition.source_id.0 == "builtin")
            .all(|definition| !definition.can_delete)
    );

    // Added by hand, a repository's folder stays that one source. Another repository linking
    // out of the project is left out without making every skill's status unknown.
    runtime
        .register_skill_source(
            SkillSourceScope::Project(project),
            &repository.join(".agents/skills"),
        )
        .await
        .unwrap();
    let linked = scratch.path().join("project/linked/.claude");
    fs::create_dir_all(scratch.path().join("project/linked/.git")).unwrap();
    fs::create_dir_all(&linked).unwrap();
    fs::create_dir_all(scratch.path().join("outside")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(scratch.path().join("outside"), linked.join("skills")).unwrap();
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(snapshot.discovery_complete);
    let nested: Vec<_> = snapshot
        .definitions
        .iter()
        .filter(|skill| skill.name == "nested")
        .collect();
    assert_eq!(nested.len(), 1);
    assert!(!nested[0].source_id.0.starts_with("fixed:"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unregister_preserves_files_and_delete_removes_only_the_confirmed_definition() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let source = scratch.path().join("custom-skills");
    let file = write_skill(&source, "review", "Review", "body");
    let resource = file.parent().unwrap().join("notes.md");
    fs::write(&resource, "keep this resource").unwrap();
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();
    runtime
        .unregister_skill_source(registered.id)
        .await
        .unwrap();
    assert!(file.is_file());
    assert!(resource.is_file());

    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let skill = snapshot
        .definitions
        .iter()
        .find(|definition| definition.name == "review")
        .unwrap();
    let identity = skill.identity.clone();
    let revision = skill.revision.clone();
    runtime
        .delete_skill_definition(Some(project), identity, revision)
        .await
        .unwrap();
    assert!(!file.exists());
    assert!(file.parent().unwrap().is_dir());
    assert_eq!(fs::read_to_string(resource).unwrap(), "keep this resource");
    let sources = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(
        sources
            .sources
            .iter()
            .any(|source| source.id == registered.id)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A skill swapped for a symlink or edited after the snapshot cannot be read, revealed or deleted.
#[tokio::test]
async fn a_definition_that_changed_since_the_snapshot_is_refused_and_kept() {
    for symlinked in [
        #[cfg(unix)]
        true,
        false,
    ] {
        let scratch = TempDir::new().unwrap();
        let runtime = Runtime::open_local(scratch.path()).await.unwrap();
        let project = project(&runtime, &scratch).await;
        let source = scratch.path().join("custom-skills");
        let file = write_skill(&source, "review", "Review", "first body");
        let registered = runtime
            .register_skill_source(SkillSourceScope::User, &source)
            .await
            .unwrap();
        let skill = runtime
            .skill_management_snapshot(Some(project))
            .await
            .unwrap()
            .definitions
            .into_iter()
            .find(|definition| definition.name == "review")
            .unwrap();
        let target = file.with_file_name("saved.md");
        if symlinked {
            fs::rename(&file, &target).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink("saved.md", &file).unwrap();
            assert!(matches!(
                runtime
                    .read_skill_definition(
                        Some(project),
                        skill.identity.clone(),
                        skill.revision.clone(),
                    )
                    .await,
                Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
            ));
            assert!(matches!(
                runtime
                    .skill_definition_reveal_path(
                        Some(project),
                        skill.identity.clone(),
                        skill.revision.clone(),
                    )
                    .await,
                Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
            ));
        } else {
            write_skill(&source, "review", "Changed", "new body");
        }
        assert!(matches!(
            runtime
                .delete_skill_definition(Some(project), skill.identity, skill.revision)
                .await,
            Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
        ));
        assert!(file.is_file());
        assert_eq!(
            fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink(),
            symlinked
        );
        assert_eq!(target.is_file(), symlinked);
        assert!(
            runtime
                .skill_management_snapshot(Some(project))
                .await
                .unwrap()
                .sources
                .iter()
                .any(|source| source.id == registered.id)
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

/// The preview is checked again at install, before anything is fetched or written.
#[tokio::test]
async fn install_rejects_a_destination_that_changed_after_preview() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("user-skills");
    fs::create_dir_all(&source).unwrap();
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();
    runtime
        .add_github_skill_repository("example/skills".into())
        .await
        .unwrap();
    let preview = async || {
        let destination = GitHubSkillDestination {
            scope: SkillSourceScope::User,
            source_id: registered.id.clone(),
        };
        match runtime
            .preview_discovered_github_skill_install(github_candidate(), destination)
            .await
            .unwrap()
        {
            GitHubSkillInstallPreviewOutcome::Ready(preview) => preview,
            other => panic!("unexpected preview result: {other:?}"),
        }
    };

    let first = preview().await;
    let target = first.target_path().to_path_buf();
    fs::create_dir(&target).unwrap();
    let sentinel = target.join("keep.txt");
    fs::write(&sentinel, b"preserve").unwrap();
    assert_eq!(
        runtime
            .install_discovered_github_skill(first)
            .await
            .unwrap(),
        GitHubSkillInstallOutcome::Conflict {
            path: target.clone()
        }
    );
    assert_eq!(fs::read(sentinel).unwrap(), b"preserve");

    fs::remove_dir_all(target).unwrap();
    let second = preview().await;
    let moved_source = scratch.path().join("moved-user-skills");
    fs::rename(&source, &moved_source).unwrap();
    fs::create_dir(&source).unwrap();
    assert_eq!(
        runtime
            .install_discovered_github_skill(second)
            .await
            .unwrap(),
        GitHubSkillInstallOutcome::Rejected(GitHubSkillIssue::DestinationChanged)
    );
    assert!(!source.join("demo-skill").exists());
    assert!(!moved_source.join("demo-skill").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn github_candidate() -> GitHubSkillCandidate {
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
        name: "demo-skill".into(),
        description: "Demo skill".into(),
        file_count: 1,
        total_bytes: 10,
    }
}
