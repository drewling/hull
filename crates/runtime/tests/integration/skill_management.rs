use hull_core::{CommandId, ProjectId};
use hull_providers::Route;
use hull_runtime::{Runtime, ShutdownMode, SkillDefinitionStatus, SkillSourceScope};
use hull_store::Store;
use std::{fs, path::Path};
use tempfile::TempDir;

fn runtime(root: &Path) -> Runtime {
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        Vec::<Route>::new(),
        Vec::new(),
    )
    .unwrap()
}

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
            CommandId::new(),
            project,
            "Skills fixture".into(),
            directory.path().join("project"),
        )
        .await
        .unwrap();
    project
}

#[tokio::test]
async fn disabling_the_winning_definition_promotes_the_shadowed_skill_and_reenable_restores_it() {
    let scratch = TempDir::new().unwrap();
    let runtime = runtime(scratch.path());
    let project_root = scratch.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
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
    let winner_source = winner.source_id.clone();
    let shadowed = snapshot
        .definitions
        .iter()
        .find(|definition| definition.description == "User review")
        .unwrap();
    assert_eq!(shadowed.status, SkillDefinitionStatus::Shadowed);
    assert_eq!(shadowed.shadowed_by, Some(winner_source));
    let identity = winner.identity.clone();
    let revision = winner.revision.clone();
    runtime
        .set_skill_definition_enabled(Some(project), identity.clone(), revision.clone(), false)
        .await
        .unwrap();
    let disabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(disabled.definitions.iter().any(|definition| {
        definition.identity == identity && definition.status == SkillDefinitionStatus::Disabled
    }));
    assert!(disabled.definitions.iter().any(|definition| {
        definition.description == "User review"
            && definition.status == SkillDefinitionStatus::Active
    }));

    let disabled_definition = disabled
        .definitions
        .iter()
        .find(|definition| definition.identity == identity)
        .unwrap();
    assert!(disabled_definition.would_be_active);
    assert_eq!(disabled_definition.would_shadow, None);
    runtime
        .set_skill_definition_enabled(
            Some(project),
            identity,
            disabled_definition.revision.clone(),
            true,
        )
        .await
        .unwrap();
    let enabled = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap();
    assert!(enabled.definitions.iter().any(|definition| {
        definition.description == "Project review"
            && definition.status == SkillDefinitionStatus::Active
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unregister_preserves_files_and_delete_removes_only_the_confirmed_definition() {
    let scratch = TempDir::new().unwrap();
    let runtime = runtime(scratch.path());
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
    let runtime = runtime(scratch.path());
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
async fn symlinked_skill_target_rejects_delete_and_preserves_target() {
    use std::os::unix::fs::symlink;

    let scratch = TempDir::new().unwrap();
    let runtime = runtime(scratch.path());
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

    let result = runtime
        .delete_skill_definition(Some(project), skill.identity, skill.revision)
        .await;
    assert!(matches!(
        result,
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
    let runtime = runtime(scratch.path());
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
    let first = runtime(scratch.path());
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

    let second = runtime(scratch.path());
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
    let runtime = runtime(scratch.path());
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
