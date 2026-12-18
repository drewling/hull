use super::*;

use crate::{skills::SkillRegistry, tests::canonical_tempfile as tempfile};

fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

#[test]
fn malformed_quotes_missing_arguments_and_escaping_context_files_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let outside = temp.path().join("outside.md");
    let user = temp.path().join("user");
    let source = write(
        &project,
        ".agents/commands/triage.md",
        "Need $2 and @../outside.md",
    );
    fs::write(outside, "not allowed").unwrap();
    let registry =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());

    assert_eq!(
        registry.parse("/triage 'unterminated"),
        Err(CommandError::InvalidArguments)
    );
    let missing = registry.parse("/triage only-one").unwrap().unwrap();
    assert_eq!(
        registry.expand(&missing, Some(&project)),
        Err(CommandError::MissingArgument(2))
    );
    write(
        &project,
        ".agents/commands/triage.md",
        "Read @../outside.md",
    );
    let refreshed =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
    let invocation = refreshed.parse("/triage ok value").unwrap().unwrap();
    assert_eq!(
        refreshed.expand(&invocation, Some(&project)),
        Err(CommandError::ContextFile)
    );
    assert!(source.exists());
}

#[test]
fn context_files_leave_inline_at_text_literal_and_expand_paths_with_spaces() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    write(
        &project,
        ".agents/commands/triage.md",
        r#"Email name@example.com. Read @"docs/release notes.md" and keep $1."#,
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
