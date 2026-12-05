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

#[cfg(unix)]
#[test]
fn discovery_does_not_adopt_skills_from_a_replaced_project_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    fs::create_dir(&root).unwrap();
    write_skill(
        &outside,
        ".agents/skills/escape/SKILL.md",
        "escape",
        "outside",
        "outside secret",
    );
    fs::rename(&root, temp.path().join("original")).unwrap();
    std::os::unix::fs::symlink(&outside, &root).unwrap();
    let registry = SkillRegistry::discover(Some(&root), None);
    assert!(registry.entries().is_empty());
    assert!(matches!(
        registry.load("escape"),
        Err(SkillLoadError::NotFound)
    ));
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|item| item.kind == SkillDiagnosticKind::IncompleteDiscovery)
    );
}

#[test]
fn project_skill_wins_and_shadowed_definitions_are_reported() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let project_skill = write_skill(
        &project,
        ".agents/skills/review-diff/SKILL.md",
        "review-diff",
        "Review the project changes.",
        "project body",
    );
    let lower_project_skill = write_skill(
        &project,
        ".claude/skills/review-diff/SKILL.md",
        "review-diff",
        "Lower-priority project duplicate.",
        "duplicate body",
    );
    let user_skill = write_skill(
        &user,
        ".agents/skills/review-diff/SKILL.md",
        "review-diff",
        "User duplicate.",
        "user body",
    );

    let registry = SkillRegistry::discover(Some(&project), Some(&user));
    let skill = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "review-diff")
        .unwrap();
    assert_eq!(skill.source, project_skill);
    assert_eq!(skill.scope, SkillScope::Project);
    assert_eq!(skill.shadowed_sources.len(), 2);
    assert_eq!(registry.diagnostics().len(), 2);
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|item| item.source == lower_project_skill)
    );
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|item| item.source == user_skill)
    );
    let model_index = registry.model_index();
    assert!(model_index.contains("review-diff"));
    assert!(model_index.contains(&format!(
        "Skill definition at {}: duplicate skill `review-diff` is shadowed by a higher-priority source",
        lower_project_skill.display()
    )));
    assert!(!model_index.contains("duplicate body"));
    assert_eq!(registry.load("review-diff").unwrap().body, "project body");
}

#[test]
fn malformed_and_manual_only_skills_remain_hidden_from_model_index() {
    let temp = tempfile::tempdir().unwrap();
    let user = temp.path().join("user");
    let malformed = user.join(".claude/skills/incomplete/SKILL.md");
    fs::create_dir_all(malformed.parent().unwrap()).unwrap();
    fs::write(&malformed, "---\nname: incomplete\n---\nbody").unwrap();
    write_skill(
        &user,
        ".agents/skills/manual-only/SKILL.md",
        "manual-only",
        "Manual invocation only.",
        "private procedure",
    );
    let manual_path = user.join(".agents/skills/manual-only/SKILL.md");
    fs::write(
        &manual_path,
        "---\nname: manual-only\ndescription: Manual invocation only.\ndisable-model-invocation: true\n---\nprivate procedure",
    )
    .unwrap();

    let registry = SkillRegistry::discover(None, Some(&user));
    assert_eq!(registry.diagnostics().len(), 1);
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|item| item.source == malformed)
    );
    let model_index = registry.model_index();
    assert!(!model_index.contains("manual-only"));
    assert!(model_index.contains(&format!(
        "Skill definition at {}: skill metadata requires non-empty `name` and `description`",
        malformed.display()
    )));
    assert!(!model_index.contains("private procedure"));
    assert!(matches!(
        registry.load_for_model("manual-only"),
        Err(SkillLoadError::Disabled)
    ));
    assert!(matches!(
        registry.load_for_model("incomplete"),
        Err(SkillLoadError::InvalidDefinition)
    ));
}

#[test]
fn malformed_skill_frontmatter_reports_file_relative_line() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let source = project.join(".agents/skills/broken/SKILL.md");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        "---\nname: broken\ndescription: Invalid frontmatter.\n@invalid\n---\nbody",
    )
    .unwrap();

    let registry = SkillRegistry::discover(Some(&project), None);
    let diagnostic = registry
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.source == source)
        .expect("malformed skill has a discovery diagnostic");

    assert!(diagnostic.message.contains("line 4"));
}

#[test]
fn truncated_project_skill_root_does_not_admit_colliding_user_skill() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let project_skills = project.join(".agents/skills");
    fs::create_dir_all(&project_skills).unwrap();

    let omitted_directory = project_skills.join("unseen-project-skill");
    fs::create_dir(&omitted_directory).unwrap();
    fs::write(
        omitted_directory.join("SKILL.md"),
        "---\nname: truncated-collision\ndescription: Project skill.\n---\nproject body",
    )
    .unwrap();
    write_skill(
        &project,
        ".agents/skills/hull-work/SKILL.md",
        "hull-work",
        "Project override of Hull work.",
        "project body",
    );
    write_skill(
        &user,
        ".agents/skills/truncated-collision/SKILL.md",
        "truncated-collision",
        "Lower-priority user skill.",
        "user body",
    );

    let registry = SkillRegistry::discover_with_directory_limit(Some(&project), Some(&user), 0);

    assert!(
        registry
            .entries()
            .iter()
            .all(|entry| entry.name != "truncated-collision")
    );
    assert!(matches!(
        registry.load("hull-work"),
        Err(SkillLoadError::NotFound)
    ));
    assert!(registry.diagnostics().iter().any(|diagnostic| {
        diagnostic.kind == SkillDiagnosticKind::IncompleteDiscovery
            && diagnostic.source == project_skills
    }));
}

#[test]
fn project_skill_discovery_isolated_between_roots() {
    let temp = tempfile::tempdir().unwrap();
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    write_skill(
        &project_a,
        ".agents/skills/only-a/SKILL.md",
        "only-a",
        "Only for project A.",
        "A body",
    );
    write_skill(
        &project_b,
        ".agents/skills/only-b/SKILL.md",
        "only-b",
        "Only for project B.",
        "B body",
    );
    let registry_a = SkillRegistry::discover(Some(&project_a), None);
    let registry_b = SkillRegistry::discover(Some(&project_b), None);

    assert!(
        registry_a
            .entries()
            .iter()
            .any(|entry| entry.name == "only-a")
    );
    assert!(
        !registry_a
            .entries()
            .iter()
            .any(|entry| entry.name == "only-b")
    );
    assert!(
        registry_b
            .entries()
            .iter()
            .any(|entry| entry.name == "only-b")
    );
    assert!(
        !registry_b
            .entries()
            .iter()
            .any(|entry| entry.name == "only-a")
    );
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

#[test]
fn metadata_discovery_stops_at_frontmatter_even_when_the_body_is_large() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let body = "x".repeat(32 * 1024);
    write_skill(
        &project,
        ".agents/skills/large-body/SKILL.md",
        "large-body",
        "A skill with a body larger than the metadata read limit.",
        &body,
    );

    let registry = SkillRegistry::discover(Some(&project), None);

    assert_eq!(registry.entries().len(), 4);
    assert_eq!(registry.load("large-body").unwrap().body, body);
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

    assert_eq!(registry.entries().len(), 3);
    assert_eq!(registry.diagnostics().len(), 1);
    let diagnostic = &registry.diagnostics()[0];
    assert_eq!(diagnostic.source, source);
    assert_eq!(diagnostic.kind, SkillDiagnosticKind::Definition);
    assert_eq!(
        diagnostic.message,
        "skill metadata file is a symlink and was ignored"
    );
    assert!(
        registry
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

#[test]
fn skills_beyond_the_former_registry_limit_remain_indexed_and_loadable() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    for index in 0..65 {
        let name = format!("skill-{index}");
        write_skill(
            &project,
            &format!(".agents/skills/{name}/SKILL.md"),
            &name,
            "A small skill.",
            "body",
        );
    }
    let registry = SkillRegistry::discover(Some(&project), None);
    assert_eq!(registry.entries().len(), 68);
    let index = registry.model_index();
    assert!(index.contains("- skill-64: A small skill."));
    assert!(!index.contains("additional skills omitted"));
    assert_eq!(registry.load_for_model("skill-64").unwrap().body, "body");
}

#[test]
fn model_index_reports_only_skills_excluded_by_its_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let skill_count = MAX_INDEX_BYTES / 320 + 5;
    let description = "x".repeat(320);
    for index in 0..skill_count {
        let name = format!("skill-{index:02}");
        write_skill(
            &project,
            &format!(".agents/skills/{name}/SKILL.md"),
            &name,
            &description,
            "body",
        );
    }
    let registry = SkillRegistry::discover(Some(&project), None);
    let index = registry.model_index();
    let indexed_count = index
        .lines()
        .filter(|line| line.starts_with("- skill-"))
        .count();
    let byte_omissions = skill_count - indexed_count;

    assert!(byte_omissions > 0);
    assert!(index.contains(&format!(
        "- {byte_omissions} additional skills omitted from this index."
    )));
    assert!(index.len() <= MAX_INDEX_BYTES + 128);
}
