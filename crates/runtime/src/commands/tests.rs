use super::*;

use crate::{skills::SkillRegistry, tests::canonical_tempfile as tempfile};

fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

#[test]
fn context_files_outside_the_project_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    write(
        &project,
        ".agents/commands/triage.md",
        "Read @../outside.md",
    );
    fs::write(temp.path().join("outside.md"), "not allowed").unwrap();
    let registry =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
    let invocation = registry.parse("/triage ok value").unwrap().unwrap();
    assert_eq!(
        registry.expand(&invocation, Some(&project)),
        Err(CommandError::ContextFile)
    );
}

#[test]
fn commands_count_arguments_from_zero_and_namespace_subfolders() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    write(
        &project,
        ".claude/commands/frontend/component.md",
        "---\nargument-hint: $1\n---\n0=$0 1=$1 i=$ARGUMENTS[0] none=$2 price=\\$1 all=$ARGUMENTS",
    );
    write(&project, ".claude/commands/plain.md", "Review.");
    let skill =
        "---\ndisable-model-invocation: true\n---\nShip $ARGUMENTS from ${CLAUDE_SKILL_DIR}.";
    write(&project, ".claude/skills/ship/SKILL.md", skill);
    let skills = SkillRegistry::discover(Some(&project), None);
    let registry = CommandRegistry::discover(Some(&project), None, &skills);
    let layer = |message: &str| {
        registry
            .expand_message(message)
            .unwrap()
            .unwrap()
            .instruction_layer
    };

    let expanded = layer("/frontend:component \"a b\" c");
    assert!(
        expanded.contains("0=a b 1=c i=a b none=$2 price=$1 all=\"a b\" c"),
        "{expanded}"
    );
    assert!(!expanded.contains("argument-hint"));
    // A stray quote is text, and arguments nothing takes follow the body.
    assert!(layer("/plain why doesn't it").contains("Review.\n\nARGUMENTS: why doesn't it"));
    assert!(layer("/plain ask @someone").ends_with("ARGUMENTS: ask @someone\n</hull-command>"));
    // Only the user may run this skill, so typing it carries the body.
    let ship = layer("/ship now");
    assert!(ship.contains("Ship now from "), "{ship}");
    assert!(
        ship.replace('\\', "/").contains(".claude/skills/ship."),
        "{ship}"
    );
}

#[test]
fn nested_command_folders_share_the_discovery_limit() {
    let temp = tempfile::tempdir().unwrap();
    let commands = temp.path().join("commands");
    write(&commands, "nested/one.txt", "not a command");
    write(&commands, "nested/two.txt", "not a command");
    let mut remaining_entries = 2;
    let mut candidates = Vec::new();
    let mut diagnostics = Vec::new();

    assert!(discover_directory(
        (&commands, ""),
        "project commands",
        CommandScope::Project,
        0,
        &mut remaining_entries,
        &mut candidates,
        &mut diagnostics,
    ));
    assert_eq!(remaining_entries, 0);
    assert_eq!(
        diagnostics.last().map(|diagnostic| diagnostic.kind),
        Some(CommandDiagnosticKind::IncompleteDiscovery)
    );
}

#[test]
fn context_files_leave_inline_at_text_literal_and_expand_paths_with_spaces() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    write(
        &project,
        ".agents/commands/triage.md",
        r#"Email name@example.com. Read @"docs/release notes.md" and keep $0."#,
    );
    write(&project, "example.com", "must stay private");
    write(&project, "docs/release notes.md", "release details");
    let registry =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
    let invocation = registry.parse("/triage x@y").unwrap().unwrap();

    let expanded = registry.expand(&invocation, Some(&project)).unwrap();

    assert!(expanded.instruction_layer.contains("name@example.com"));
    assert!(expanded.instruction_layer.contains("x@y"));
    assert!(expanded.instruction_layer.contains("release details"));
    assert!(!expanded.instruction_layer.contains("must stay private"));
}

#[test]
fn oversized_command_file_is_rejected_when_invoked_but_still_listed() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let command = project.join(".agents/commands/inspect.md");
    fs::create_dir_all(command.parent().unwrap()).unwrap();
    let mut contents =
        String::from("---\ndescription: Inspect focused evidence\n---\nDo detailed work.\n");
    contents.push_str(&"x".repeat(crate::MAX_PROJECT_FILE_BYTES));
    fs::write(&command, contents).unwrap();

    let registry =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
    let entry = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "inspect")
        .unwrap();
    assert_eq!(entry.description, "Inspect focused evidence");
    let invocation = registry.parse("/inspect").unwrap().unwrap();
    assert_eq!(
        registry.expand(&invocation, Some(&project)),
        Err(CommandError::TooLarge)
    );
}
