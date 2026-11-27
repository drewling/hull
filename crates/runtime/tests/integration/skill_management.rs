use hull_core::ProjectId;
use hull_runtime::{
    Runtime, ShutdownMode, SkillDefinitionStatus, SkillSourceKind, SkillSourceScope,
    skills::discovery::{
        GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallIssue,
        GitHubSkillInstallOutcome, GitHubSkillInstallPreviewOutcome,
        GitHubSkillRepositoryAddOutcome, GitHubSkillRepositoryId,
        GitHubSkillRepositoryRemoveOutcome, GitHubSkillScanIssue, GitHubSkillScanStatus,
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
async fn disabling_the_winning_definition_promotes_the_shadowed_skill() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let project_skills = scratch.path().join("project-source");
    let user_skills = scratch.path().join("user-source");
    write_skill(&project_skills, "review", "Project review", "project body");
    write_skill(&user_skills, "review", "User review", "user body");
    runtime
        .register_skill_source(SkillSourceScope::Project(project), &project_skills)
        .await
        .unwrap();
    runtime
        .register_skill_source(SkillSourceScope::User, &user_skills)
        .await
        .unwrap();

    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let winner = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "Project review")
        .unwrap();
    assert_eq!(winner.status, SkillDefinitionStatus::Active);
    let identity = winner.identity.clone();
    let revision = winner.revision.clone();
    runtime
        .set_skill_definition_enabled(Some(project), identity.clone(), revision, false)
        .await
        .unwrap();
    let disabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let disabled_winner = disabled
        .definitions
        .iter()
        .find(|definition| definition.identity == identity)
        .unwrap();
    let promoted = disabled
        .definitions
        .iter()
        .find(|definition| definition.description == "User review")
        .unwrap();
    assert_eq!(disabled_winner.status, SkillDefinitionStatus::Disabled);
    assert!(disabled_winner.would_be_active);
    assert_eq!(disabled_winner.shadowed_by_if_enabled, None);
    assert_eq!(promoted.status, SkillDefinitionStatus::Active);
    assert_eq!(
        disabled_winner.effective_same_name,
        Some(promoted.identity.clone())
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reenabling_the_winner_restores_project_precedence() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let project_skills = scratch.path().join("project-source");
    let user_skills = scratch.path().join("user-source");
    write_skill(&project_skills, "review", "Project review", "project body");
    write_skill(&user_skills, "review", "User review", "user body");
    runtime
        .register_skill_source(SkillSourceScope::Project(project), &project_skills)
        .await
        .unwrap();
    runtime
        .register_skill_source(SkillSourceScope::User, &user_skills)
        .await
        .unwrap();

    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let winner = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "Project review")
        .unwrap();
    assert_eq!(winner.status, SkillDefinitionStatus::Active);
    let identity = winner.identity.clone();
    runtime
        .set_skill_definition_enabled(
            Some(project),
            identity.clone(),
            winner.revision.clone(),
            false,
        )
        .await
        .unwrap();
    let disabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let disabled_winner = disabled
        .definitions
        .iter()
        .find(|definition| definition.identity == identity)
        .unwrap();
    runtime
        .set_skill_definition_enabled(
            Some(project),
            identity,
            disabled_winner.revision.clone(),
            true,
        )
        .await
        .unwrap();

    let enabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let restored_winner = enabled
        .definitions
        .iter()
        .find(|definition| definition.description == "Project review")
        .unwrap();
    let shadowed = enabled
        .definitions
        .iter()
        .find(|definition| definition.description == "User review")
        .unwrap();
    assert_eq!(restored_winner.status, SkillDefinitionStatus::Active);
    assert_eq!(shadowed.status, SkillDefinitionStatus::Shadowed);
    assert_eq!(
        shadowed.shadowed_by,
        Some(restored_winner.source_id.clone())
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn disabling_a_lower_priority_definition_reports_its_project_shadow() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let project_skills = scratch.path().join("project-source");
    let user_skills = scratch.path().join("user-source");
    write_skill(&project_skills, "review", "Project review", "project body");
    write_skill(&user_skills, "review", "User review", "user body");
    runtime
        .register_skill_source(SkillSourceScope::Project(project), &project_skills)
        .await
        .unwrap();
    runtime
        .register_skill_source(SkillSourceScope::User, &user_skills)
        .await
        .unwrap();

    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let winner = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "Project review")
        .unwrap();
    let lower_priority = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "User review")
        .unwrap();
    runtime
        .set_skill_definition_enabled(
            Some(project),
            lower_priority.identity.clone(),
            lower_priority.revision.clone(),
            false,
        )
        .await
        .unwrap();

    let disabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let disabled_lower = disabled
        .definitions
        .iter()
        .find(|definition| definition.description == "User review")
        .unwrap();
    assert_eq!(disabled_lower.status, SkillDefinitionStatus::Disabled);
    assert_eq!(
        disabled_lower.shadowed_by_if_enabled,
        Some(winner.source_id.clone())
    );
    assert!(!disabled_lower.would_be_active);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
async fn orphaned_install_staging_directory_is_excluded_from_skill_discovery() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("custom-skills");

    let orphan_file = write_skill(
        &source,
        "interrupted",
        "Interrupted install",
        "partial body",
    );
    let orphan_directory = source.join(".hull-skill-install-orphan");
    fs::rename(orphan_file.parent().unwrap(), &orphan_directory).unwrap();
    let orphan_file = orphan_directory.join("SKILL.md");
    let hidden_file = write_skill(&source, "hidden", "Hidden user skill", "body");
    fs::rename(hidden_file.parent().unwrap(), source.join(".custom-skill")).unwrap();
    write_skill(&source, "visible", "Visible user skill", "body");
    runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();

    let snapshot = runtime.skill_management_snapshot(None).await.unwrap();
    assert!(
        snapshot
            .definitions
            .iter()
            .any(|definition| definition.description == "Visible user skill")
    );
    assert!(
        snapshot
            .definitions
            .iter()
            .any(|definition| definition.description == "Hidden user skill")
    );
    assert!(
        !snapshot
            .definitions
            .iter()
            .any(|definition| definition.description == "Interrupted install")
    );
    assert_eq!(
        fs::read_to_string(&orphan_file).unwrap(),
        "---\nname: interrupted\ndescription: Interrupted install\n---\npartial body"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reserved_install_directory_does_not_consume_discovery_limit() {
    // Match the Runtime's existing MAX_DISCOVERED_DIRECTORIES bound.
    const DIRECTORY_LIMIT: usize = 512;
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("custom-skills");
    for index in 0..DIRECTORY_LIMIT {
        write_skill(
            &source,
            &format!("boundary-{index:03}"),
            &format!("Boundary skill {index}"),
            "body",
        );
    }
    let orphan_file = write_skill(
        &source,
        "interrupted",
        "Interrupted install",
        "partial body",
    );
    let orphan_directory = source.join(".hull-skill-install-orphan");
    fs::rename(orphan_file.parent().unwrap(), &orphan_directory).unwrap();
    let orphan_file = orphan_directory.join("SKILL.md");
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();

    let snapshot = runtime.skill_management_snapshot(None).await.unwrap();
    let definitions: Vec<_> = snapshot
        .definitions
        .iter()
        .filter(|definition| definition.source_id == registered.id)
        .collect();
    assert!(snapshot.discovery_complete);
    assert_eq!(definitions.len(), DIRECTORY_LIMIT);
    assert!(
        definitions
            .iter()
            .any(|definition| definition.name == "boundary-511")
    );
    assert!(
        !definitions
            .iter()
            .any(|definition| definition.description == "Interrupted install")
    );
    assert_eq!(
        fs::read_to_string(&orphan_file).unwrap(),
        "---\nname: interrupted\ndescription: Interrupted install\n---\npartial body"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn excessive_staging_directories_mark_discovery_incomplete_at_raw_scan_cap() {
    // 512 skill slots, one staging allowance, then one overflow probe.
    const STAGING_DIRECTORY_COUNT: usize = 514;
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("custom-skills");
    for index in 0..STAGING_DIRECTORY_COUNT {
        let orphan_file = write_skill(
            &source,
            &format!("interrupted-{index:03}"),
            "Interrupted install",
            "partial body",
        );
        let staging_directory = source.join(format!(".hull-skill-install-{index:03}"));
        fs::rename(orphan_file.parent().unwrap(), staging_directory).unwrap();
    }
    let registered_source = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap()
        .path
        .unwrap();

    let snapshot = runtime.skill_management_snapshot(None).await.unwrap();
    assert!(!snapshot.discovery_complete);
    assert!(snapshot.diagnostics.iter().any(|diagnostic| {
        diagnostic.source == registered_source
            && diagnostic.message
                == "skill directory raw-entry scan limit reached; additional skills may be missing"
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn exact_definition_read_uses_identity_for_shadowed_and_disabled_files() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let fixed_root = scratch.path().join("project/.agents/skills");
    let user_root = scratch.path().join("user-skills");
    write_skill(&fixed_root, "review", "Fixed review", "fixed body");
    write_skill(&user_root, "review", "User review", "user body");
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &user_root)
        .await
        .unwrap();
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    let fixed = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "Fixed review")
        .unwrap()
        .clone();
    let shadowed = snapshot
        .definitions
        .iter()
        .find(|definition| definition.source_id == registered.id)
        .unwrap()
        .clone();
    assert_eq!(shadowed.status, SkillDefinitionStatus::Shadowed);
    let loaded_shadowed = runtime
        .read_skill_definition(Some(project), shadowed.identity, shadowed.revision)
        .await
        .unwrap();
    assert_eq!(loaded_shadowed.body, "user body");

    runtime
        .set_skill_definition_enabled(
            Some(project),
            fixed.identity.clone(),
            fixed.revision.clone(),
            false,
        )
        .await
        .unwrap();
    let disabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap()
        .definitions
        .into_iter()
        .find(|definition| definition.identity == fixed.identity)
        .unwrap();
    assert_eq!(disabled.status, SkillDefinitionStatus::Disabled);
    let loaded_disabled = runtime
        .read_skill_definition(Some(project), disabled.identity, disabled.revision)
        .await
        .unwrap();
    assert_eq!(loaded_disabled.body, "fixed body");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn fixed_root_reveal_requires_the_current_definition_revision() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let fixed_root = scratch.path().join("project/.agents/skills");
    let file = write_skill(&fixed_root, "review", "Fixed review", "body");
    let definition = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap()
        .definitions
        .into_iter()
        .find(|definition| definition.description == "Fixed review")
        .unwrap();
    assert!(definition.can_delete);
    let revealed = runtime
        .skill_definition_reveal_path(
            Some(project),
            definition.identity.clone(),
            definition.revision.clone(),
        )
        .await
        .unwrap();
    // TempDir may use macOS's /var alias while Runtime returns the canonical path.
    assert_eq!(revealed, file.canonicalize().unwrap());

    write_skill(&fixed_root, "review", "Fixed review", "changed body");
    let stale = runtime
        .skill_definition_reveal_path(Some(project), definition.identity, definition.revision)
        .await;
    assert!(matches!(
        stale,
        Err(hull_runtime::RuntimeError::SkillDefinitionChanged(_))
    ));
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
async fn duplicate_source_registration_is_a_no_change_conflict() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let source = scratch.path().join("custom-skills");
    let file = write_skill(&source, "review", "Review", "body");
    let registered = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();

    let duplicate = runtime
        .register_skill_source(SkillSourceScope::User, &source)
        .await;
    assert!(matches!(
        duplicate,
        Err(hull_runtime::RuntimeError::SkillSourceConflict(_))
    ));
    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert_eq!(
        snapshot
            .sources
            .iter()
            .filter(|row| row.id == registered.id)
            .count(),
        1
    );
    assert!(file.is_file());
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
async fn incomplete_discovery_does_not_claim_an_effective_definition() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&runtime, &scratch).await;
    let project_root = scratch.path().join("project");
    let fixed_skills = project_root.join(".agents/skills");
    write_skill(&fixed_skills, "review", "Project review", "body");
    let large_source = scratch.path().join("many-skills");
    for index in 0..513 {
        fs::create_dir_all(large_source.join(format!("skill-{index:04}"))).unwrap();
    }
    runtime
        .register_skill_source(SkillSourceScope::User, &large_source)
        .await
        .unwrap();

    let snapshot = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(!snapshot.discovery_complete);
    let definition = snapshot
        .definitions
        .iter()
        .find(|definition| definition.name == "review")
        .unwrap();
    assert_eq!(definition.status, SkillDefinitionStatus::Indeterminate);
    assert_eq!(definition.effective_same_name, None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn skill_sources_and_disabled_definitions_survive_runtime_reopen() {
    let scratch = TempDir::new().unwrap();
    let first = Runtime::open_local(scratch.path()).await.unwrap();
    let project = project(&first, &scratch).await;
    let source = scratch.path().join("custom-skills");
    write_skill(&source, "review", "Review", "body");
    let registered = first
        .register_skill_source(SkillSourceScope::User, &source)
        .await
        .unwrap();
    let definition = first
        .skill_management_snapshot(Some(project))
        .await
        .unwrap()
        .definitions
        .into_iter()
        .find(|definition| definition.name == "review")
        .unwrap();
    first
        .set_skill_definition_enabled(
            Some(project),
            definition.identity,
            definition.revision,
            false,
        )
        .await
        .unwrap();
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);

    let second = Runtime::open_local(scratch.path()).await.unwrap();
    let snapshot = second
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(
        snapshot
            .sources
            .iter()
            .any(|source| source.id == registered.id)
    );
    assert!(snapshot.definitions.iter().any(|definition| {
        definition.name == "review" && definition.status == SkillDefinitionStatus::Disabled
    }));
    second.shutdown(ShutdownMode::Drain).await.unwrap();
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
async fn github_repositories_must_be_explicitly_added_and_normalize_input() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let initial = runtime.github_skill_repositories().await.unwrap();
    assert!(initial.sources.is_empty());
    assert_eq!(initial.suggestions.len(), 2);
    let repository = GitHubSkillRepositoryId {
        owner: "anthropics".into(),
        repo: "skills".into(),
    };
    let unadded = runtime
        .scan_github_skill_repository(repository.clone())
        .await
        .unwrap();
    assert_eq!(
        unadded.status,
        GitHubSkillScanStatus::Incomplete(GitHubSkillScanIssue::SourceNotAdded)
    );
    assert!(matches!(
        runtime
            .add_github_skill_repository("https://github.com/Anthropics/Skills.git/".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::Added(source)
            if source.id == repository
                && source.canonical_url == "https://github.com/anthropics/skills"
    ));
    assert!(matches!(
        runtime
            .add_github_skill_repository("anthropics/skills".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::AlreadyAdded(_)
    ));
    assert_eq!(
        runtime
            .add_github_skill_repository("https://github.com.example/attacker/repo".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::InvalidInput
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn removing_a_github_repository_persists_and_preserves_user_files() {
    let scratch = TempDir::new().unwrap();
    let first = Runtime::open_local(scratch.path()).await.unwrap();
    let local_root = scratch.path().join("local-skills");
    let installed_file = write_skill(&local_root, "local", "Local skill", "keep me");
    first
        .register_skill_source(SkillSourceScope::User, &local_root)
        .await
        .unwrap();
    let repository = GitHubSkillRepositoryId {
        owner: "anthropics".into(),
        repo: "skills".into(),
    };
    assert!(matches!(
        first
            .add_github_skill_repository("anthropics/skills".into())
            .await
            .unwrap(),
        GitHubSkillRepositoryAddOutcome::Added(_)
    ));
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);

    let second = Runtime::open_local(scratch.path()).await.unwrap();
    let persisted = second.github_skill_repositories().await.unwrap();
    assert_eq!(persisted.sources.len(), 1);
    assert_eq!(persisted.sources[0].id, repository);
    assert_eq!(
        second
            .remove_github_skill_repository(repository.clone())
            .await
            .unwrap(),
        GitHubSkillRepositoryRemoveOutcome::Removed
    );
    assert_eq!(
        second
            .remove_github_skill_repository(repository.clone())
            .await
            .unwrap(),
        GitHubSkillRepositoryRemoveOutcome::NotAdded
    );
    assert!(
        second
            .github_skill_repositories()
            .await
            .unwrap()
            .sources
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(&installed_file).unwrap(),
        "---\nname: local\ndescription: Local skill\n---\nkeep me"
    );
    let scan = second
        .scan_github_skill_repository(repository)
        .await
        .unwrap();
    assert_eq!(
        scan.status,
        GitHubSkillScanStatus::Incomplete(GitHubSkillScanIssue::SourceNotAdded)
    );
    second.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn install_preview_reports_existing_target_without_changing_it() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::open_local(scratch.path()).await.unwrap();
    let source = scratch.path().join("user-skills");
    let destination = github_install_destination(&runtime, &source).await;
    let target = source.join("demo-skill");
    fs::create_dir(&target).unwrap();
    let sentinel = target.join("keep.txt");
    fs::write(&sentinel, b"preserve").unwrap();
    // TempDir may use macOS's /var alias while registered roots are canonical.
    let expected_target = target.canonicalize().unwrap();

    let outcome = runtime
        .preview_discovered_github_skill_install(github_candidate(), destination)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        GitHubSkillInstallPreviewOutcome::Conflict { target_path, .. }
            if target_path == expected_target
    ));
    assert_eq!(fs::read(sentinel).unwrap(), b"preserve");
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
