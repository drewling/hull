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

    assert_eq!(registry.entries().len(), 5);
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

/// A user with many skills can still name any of them.
#[test]
fn a_full_skill_index_keeps_every_name() {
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
    let index = SkillRegistry::discover(Some(&project), None).model_index();
    for number in 0..60 {
        assert!(
            index.contains(&format!("- skill-{number:02}: {description}")),
            "skill-{number:02} missing"
        );
    }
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
