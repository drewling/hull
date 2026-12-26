use super::*;
use crate::tests::canonical_tempfile as tempfile;

fn write_skill(root: &Path, relative: &str, name: &str, description: &str, body: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}"),
    )
    .unwrap();
    path
}

#[test]
fn loading_rereads_the_body_and_resources_stay_inside_the_skill_directory() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let skill_file = write_skill(
        &project,
        ".agents/skills/inspect/SKILL.md",
        "inspect",
        "Inspect a project.",
        "first body",
    );
    let resource = skill_file.parent().unwrap().join("reference.md");
    fs::write(&resource, "supporting reference").unwrap();
    let outside = project.join("outside.md");
    fs::write(&outside, "outside the skill").unwrap();
    let registry = SkillRegistry::discover(Some(&project), None);
    fs::write(
        &skill_file,
        "---\nname: inspect\ndescription: Inspect a project.\n---\nrefreshed body",
    )
    .unwrap();
    assert_eq!(registry.load("inspect").unwrap().body, "refreshed body");
}

#[cfg(unix)]
#[test]
fn loading_refuses_skill_and_resource_symlinks_that_escape_the_skill_directory() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let skill_file = write_skill(
        &project,
        ".agents/skills/inspect/SKILL.md",
        "inspect",
        "Inspect a project.",
        "safe body",
    );
    let skill_dir = skill_file.parent().unwrap();
    let outside = project.join("outside.md");
    fs::write(
        &outside,
        "---\nname: inspect\ndescription: Outside skill.\n---\noutside body",
    )
    .unwrap();
    let registry = SkillRegistry::discover(Some(&project), None);
    std::os::unix::fs::symlink(&outside, skill_dir.join("reference.md")).unwrap();

    fs::remove_file(&skill_file).unwrap();
    std::os::unix::fs::symlink(&outside, &skill_file).unwrap();
    assert!(matches!(
        registry.load("inspect"),
        Err(SkillLoadError::Changed)
    ));
}

#[cfg(unix)]
#[test]
fn symlinked_skill_metadata_is_reported_and_not_discovered() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let outside = temp.path().join("outside/SKILL.md");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    fs::write(
        &outside,
        "---\nname: linked\ndescription: A linked skill.\n---\nbody",
    )
    .unwrap();
    let source = project.join(".agents/skills/linked/SKILL.md");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &source).unwrap();

    let registry = SkillRegistry::discover(Some(&project), None);

    assert_eq!(registry.entries().len(), 4);
    assert_eq!(registry.diagnostics().len(), 1);
    let diagnostic = &registry.diagnostics()[0];
    assert_eq!(diagnostic.source, source);
    assert_eq!(diagnostic.kind, SkillDiagnosticKind::Definition);
    assert_eq!(
        diagnostic.message,
        "skill metadata file is a symlink and was ignored"
    );
    assert!(
        !registry
            .model_index()
            .contains("skill metadata file is a symlink and was ignored")
    );
    let commands = crate::commands::CommandRegistry::discover(Some(&project), None, &registry);
    assert_eq!(commands.diagnostics().len(), 1);
    assert!(
        commands.diagnostics()[0]
            .message
            .contains("skill metadata file is a symlink and was ignored")
    );
}

/// A small catalog stays visible, and a large one moves discovery to the tool.
#[test]
fn model_skill_index_is_bounded_without_losing_on_demand_discovery() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let description = "d".repeat(400);
    for number in 0..60 {
        let name = format!("skill-{number:02}");
        write_skill(
            &project,
            &format!(".agents/skills/{name}/SKILL.md"),
            &name,
            &description,
            "body",
        );
    }
    write_skill(
        &project,
        ".agents/skills/release-review/SKILL.md",
        "release-review",
        "Review a pull request before release.",
        "body",
    );
    let registry = SkillRegistry::discover(Some(&project), None);
    let index = registry.model_index();
    assert!(index.len() <= MAX_MODEL_SKILL_INDEX_BYTES);
    assert!(index.contains("on demand"));
    for number in 0..60 {
        assert!(
            registry
                .load_for_model(&format!("skill-{number:02}"))
                .is_ok()
        );
    }
    assert_eq!(
        registry.search("review pull request", 0).entries[0].name,
        "release-review"
    );
    assert!(index.contains("- hull-app:"));
}

#[test]
fn small_catalog_and_fuzzy_search_stay_discoverable() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    write_skill(
        &project,
        ".agents/skills/review/SKILL.md",
        "review",
        "Review a pull request for correctness.",
        "body",
    );
    write_skill(
        &project,
        ".agents/skills/reviewer/SKILL.md",
        "reviewer",
        "Review a pull request for correctness.",
        "body",
    );
    let registry = SkillRegistry::discover(Some(&project), None);
    assert!(
        registry
            .model_index()
            .contains("- review: Review a pull request for correctness.")
    );
    assert_eq!(
        registry.search("check my pull request", 0).entries[0].name,
        "review"
    );
    assert_eq!(registry.search("review", 0).entries[0].name, "review");
}

#[test]
fn unavailable_project_root_keeps_user_skills_and_builtins_available() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    write_skill(
        &user,
        ".agents/skills/inspect/SKILL.md",
        "inspect",
        "Inspect a project.",
        "body",
    );
    fs::create_dir_all(&project).unwrap();
    fs::remove_dir(&project).unwrap();

    let registry = SkillRegistry::discover(Some(&project), Some(&user));

    assert!(
        registry
            .entries()
            .iter()
            .any(|skill| skill.name == "inspect")
    );
    assert!(
        registry
            .entries()
            .iter()
            .any(|skill| skill.name == "hull-app")
    );
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery)
    );
}

#[cfg(unix)]
#[test]
fn linked_skill_folders_load_once_and_without_frontmatter() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let outside = temp.path().join("tools/real");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("SKILL.md"), "# Tool from elsewhere\n\nSteps.").unwrap();
    for skills in [user.join(".claude/skills"), project.join(".claude/skills")] {
        fs::create_dir_all(&skills).unwrap();
    }
    fs::create_dir_all(user.join(".agents/skills")).unwrap();
    symlink(&outside, user.join(".agents/skills/tool")).unwrap();
    symlink(&outside, user.join(".claude/skills/tool")).unwrap();
    symlink(temp.path().join("gone"), user.join(".claude/skills/gone")).unwrap();
    symlink(&outside, project.join(".claude/skills/escape")).unwrap();

    let registry = SkillRegistry::discover(Some(&project), Some(&user));

    let tool = registry.load("tool").unwrap();
    assert_eq!(tool.metadata.description, "Tool from elsewhere");
    assert!(tool.metadata.linked && tool.metadata.shadowed_sources.is_empty());
    assert!(tool.body.ends_with("Steps."));
    assert!(registry.load("escape").is_err());
    // The agent is told why, not only that the skill is unavailable.
    let refused = crate::skill_tool::invoke_registry(
        &registry,
        false,
        Some(&project),
        (Some("escape"), ""),
        None,
        0,
    );
    assert!(format!("{refused:?}").contains("leads outside the project"));
    let reasons = registry
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [
            "skill link leads outside the project and was not loaded",
            "skill link points to a folder that does not exist",
        ]
    );
}

#[test]
fn a_built_in_guide_is_not_a_template() {
    let skill = SkillRegistry::discover(None, None)
        .load("hull-app")
        .unwrap();
    assert_eq!(skill.expanded("typed words", None), skill.body);
}
