use hull_core::ProjectId;
use hull_runtime::{
    Runtime, ShutdownMode, SkillSourceKind, SkillSourceScope,
    skills::discovery::{
        GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallIssue,
        GitHubSkillInstallOutcome, GitHubSkillInstallPreviewOutcome,
        GitHubSkillRepositoryAddOutcome, GitHubSkillRepositoryId,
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
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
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

#[tokio::test]
async fn symlinked_skill_target_rejects_read_and_reveal() {
    use std::os::unix::fs::symlink;

    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let source = scratch.path().join("custom-skills");
    let file = write_skill(&source, "review", "Review", "body");
    runtime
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
    fs::rename(&file, &target).unwrap();
    symlink("saved.md", &file).unwrap();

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
            .skill_definition_reveal_path(Some(project), skill.identity, skill.revision,)
            .await,
        Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn symlinked_skill_target_rejects_delete_and_preserves_target() {
    use std::os::unix::fs::symlink;

    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let source = scratch.path().join("custom-skills");
    let file = write_skill(&source, "review", "Review", "body");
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
    fs::rename(&file, &target).unwrap();
    symlink("saved.md", &file).unwrap();

    assert!(matches!(
        runtime
            .delete_skill_definition(Some(project), skill.identity, skill.revision)
            .await,
        Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
    ));
    assert!(
        fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(target.is_file());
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

#[tokio::test]
async fn changed_definition_rejects_delete_without_changing_file_or_registration() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let source = scratch.path().join("custom-skills");
    let file = write_skill(&source, "review", "Review", "first body");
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
    fs::write(
        &file,
        "---\nname: review\ndescription: Changed\n---\nnew body",
    )
    .unwrap();

    let result = runtime
        .delete_skill_definition(Some(project), identity, revision)
        .await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
    ));
    assert!(file.is_file());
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

#[tokio::test]
async fn install_rejects_a_target_that_appears_after_preview_without_overwriting_it() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("user-skills");
    let destination = github_install_destination(&runtime, &source).await;
    let preview = match runtime
        .preview_discovered_github_skill_install(github_candidate(), destination)
        .await
        .unwrap()
    {
        GitHubSkillInstallPreviewOutcome::Ready(preview) => preview,
        other => panic!("unexpected preview result: {other:?}"),
    };
    let target = preview.target_path().to_path_buf();
    fs::create_dir(&target).unwrap();
    let sentinel = target.join("keep.txt");
    fs::write(&sentinel, b"preserve").unwrap();

    assert_eq!(
        runtime
            .install_discovered_github_skill(preview)
            .await
            .unwrap(),
        GitHubSkillInstallOutcome::Conflict {
            path: target.clone()
        }
    );
    assert_eq!(fs::read(sentinel).unwrap(), b"preserve");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn install_rejects_a_replaced_preview_root_before_fetching_or_writing() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("user-skills");
    let destination = github_install_destination(&runtime, &source).await;
    let preview = match runtime
        .preview_discovered_github_skill_install(github_candidate(), destination)
        .await
        .unwrap()
    {
        GitHubSkillInstallPreviewOutcome::Ready(preview) => preview,
        other => panic!("unexpected preview result: {other:?}"),
    };
    let moved_source = scratch.path().join("moved-user-skills");
    fs::rename(&source, &moved_source).unwrap();
    fs::create_dir(&source).unwrap();

    assert_eq!(
        runtime
            .install_discovered_github_skill(preview)
            .await
            .unwrap(),
        GitHubSkillInstallOutcome::Rejected(GitHubSkillInstallIssue::DestinationChanged)
    );
    assert!(!source.join("demo-skill").exists());
    assert!(!moved_source.join("demo-skill").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[ignore = "one explicitly authorized unauthenticated public GitHub fixture run; destination is scratch-only"]
async fn selected_public_fixture_scans_and_installs_one_pinned_skill() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let repository = GitHubSkillRepositoryId {
        owner: "anthropics".into(),
        repo: "skills".into(),
    };
    assert!(matches!(
        runtime
            .add_github_skill_repository("anthropics/skills".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::Added(_)
    ));
    let source_root = scratch.path().join("selected-user-skills");
    let destination = register_github_install_source(&runtime, &source_root).await;
    let expected_source_id = destination.source_id.clone();
    let source_root = fs::canonicalize(source_root).unwrap();
    let scan = runtime
        .scan_github_skill_repository(repository)
        .await
        .unwrap();
    let candidate = scan
        .candidates
        .into_iter()
        .find(|candidate| candidate.skill_path == "skills/frontend-design")
        .expect("selected public fixture candidate absent");
    println!(
        "public fixture commit={} skill_path={}",
        candidate.commit_sha, candidate.skill_path
    );
    let GitHubSkillInstallPreviewOutcome::Ready(preview) = runtime
        .preview_discovered_github_skill_install(candidate.clone(), destination)
        .await
        .unwrap()
    else {
        panic!("unexpected fixture preview result");
    };
    let expected_target = source_root.join("frontend-design");
    assert_eq!(preview.target_path(), expected_target.as_path());
    let GitHubSkillInstallOutcome::Installed {
        source_id,
        path: installed_path,
        commit_sha,
        skill_path,
    } = runtime
        .install_discovered_github_skill(preview)
        .await
        .unwrap()
    else {
        panic!("unexpected fixture install result");
    };
    assert_eq!(source_id, expected_source_id);
    assert_eq!(commit_sha, candidate.commit_sha);
    assert_eq!(skill_path, candidate.skill_path);
    assert_eq!(installed_path, expected_target);
    assert!(installed_path.join("SKILL.md").is_file());
    println!("public fixture installed at {}", installed_path.display());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn register_github_install_source(
    runtime: &Runtime,
    source: &Path,
) -> GitHubSkillDestination {
    fs::create_dir_all(source).unwrap();
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, source)
        .await
        .unwrap();
    GitHubSkillDestination {
        scope: SkillSourceScope::User,
        source_id: registered.id,
    }
}

async fn github_install_destination(runtime: &Runtime, source: &Path) -> GitHubSkillDestination {
    let destination = register_github_install_source(runtime, source).await;
    assert!(matches!(
        runtime
            .add_github_skill_repository("example/skills".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::Added(_)
    ));
    destination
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
