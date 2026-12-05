use super::*;

use crate::{skills::SkillRegistry, tests::canonical_tempfile as tempfile};

fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

#[test]
fn compact_command_preserves_free_form_guidance_without_matching_longer_names() {
    assert_eq!(
        parse_compact_command("  /compact Keep the migration choices and open blockers.\n"),
        Some(CompactCommand {
            what_to_keep: Some("Keep the migration choices and open blockers.".to_owned()),
        })
    );
    assert_eq!(
        parse_compact_command("/compact"),
        Some(CompactCommand { what_to_keep: None })
    );
    assert_eq!(parse_compact_command("/compacted text"), None);
    assert_eq!(parse_compact_command("ordinary message"), None);
}

#[test]
fn builtins_then_custom_commands_then_skills_resolve_name_collisions() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skills");
    let project_fixture = fixture.join("project");
    let user_fixture = fixture.join("user");
    write(
        &project,
        ".agents/commands/review-diff.md",
        "Project command wins.",
    );
    write(
        &project,
        ".claude/commands/help.md",
        "Shadowed by built-in.",
    );
    write(
        &user,
        ".agents/commands/review-diff.md",
        "User command loses.",
    );
    let skills = SkillRegistry::discover(Some(&project_fixture), Some(&user_fixture));
    let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);

    let review = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "review-diff")
        .unwrap();
    assert_eq!(review.kind, CommandKind::Custom);
    assert_eq!(
        review.source.as_deref(),
        Some(project.join(".agents/commands/review-diff.md").as_path())
    );
    assert!(
        review
            .shadowed_sources
            .iter()
            .any(|path| path.ends_with(".agents/skills/review-diff/SKILL.md"))
    );
    assert!(
        registry
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message.contains("built-in"))
    );
    assert_eq!(
        registry
            .entries()
            .iter()
            .find(|entry| entry.name == "help")
            .unwrap()
            .kind,
        CommandKind::BuiltIn
    );

    let invocation = registry
        .parse("/review-diff inspect \"safe argument\"")
        .unwrap()
        .unwrap();
    assert_eq!(invocation.arguments, ["inspect", "safe argument"]);
    assert_eq!(
        registry.parse("/review-diffish no-match"),
        Err(CommandError::NotFound)
    );
}

#[test]
fn command_directory_read_failure_is_reported_without_hiding_other_commands() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    write(&project, ".agents/commands", "not a directory");
    write(&project, ".claude/commands/visible.md", "visible command");

    let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());

    assert!(
        registry
            .entries()
            .iter()
            .any(|entry| entry.name == "visible")
    );
    let incomplete = registry
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind == CommandDiagnosticKind::IncompleteDiscovery)
        .collect::<Vec<_>>();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(
        incomplete[0].message,
        "project .agents/commands command directory could not be read"
    );
    let warning = registry.incomplete_discovery_warning().unwrap();
    assert!(warning.contains("Some commands may be missing"));
    assert!(warning.contains("project .agents/commands"));
    assert!(!warning.contains(temp.path().to_string_lossy().as_ref()));
}

#[test]
fn command_discovery_includes_commands_beyond_the_previous_limit() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let commands = project.join(".agents/commands");
    fs::create_dir_all(&commands).unwrap();
    for index in 0..385 {
        fs::write(commands.join(format!("command-{index:03}.md")), "command").unwrap();
    }

    let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());
    let custom_count = registry
        .entries()
        .iter()
        .filter(|entry| entry.kind == CommandKind::Custom)
        .count();

    assert_eq!(custom_count, 385);
    assert_eq!(registry.incomplete_discovery_warning(), None);
    let invocation = registry.parse("/command-384").unwrap().unwrap();
    assert_eq!(invocation.entry.name, "command-384");
}

#[test]
fn invalid_skill_metadata_does_not_claim_discovery_was_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    write(
        &project,
        ".agents/skills/bad-name/SKILL.md",
        "---\nname: Bad Name\ndescription: Invalid shortcut.\n---\n",
    );

    let skills = SkillRegistry::discover(Some(&project), None);
    assert_eq!(
        skills.diagnostics()[0].kind,
        SkillDiagnosticKind::Definition
    );
    let registry = CommandRegistry::discover(Some(&project), None, &skills);

    assert!(registry.incomplete_discovery_warning().is_none());
    assert!(registry.diagnostics().iter().any(|diagnostic| {
        diagnostic.kind == CommandDiagnosticKind::Definition
            && diagnostic.message.contains("invalid name")
    }));
}

#[test]
fn skills_beyond_the_former_registry_limit_do_not_report_incomplete_discovery() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    for index in 0..65 {
        let name = format!("skill-{index}");
        write(
            &project,
            &format!(".agents/skills/{name}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: A small skill.\n---\nbody"),
        );
    }

    let skills = SkillRegistry::discover(Some(&project), None);
    let commands = CommandRegistry::discover(Some(&project), None, &skills);

    assert!(
        commands
            .entries()
            .iter()
            .any(|entry| entry.name == "skill-64")
    );
    assert_eq!(commands.incomplete_discovery_warning(), None);
}

#[test]
fn custom_command_expands_arguments_and_checked_context_without_changing_original() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let user = temp.path().join("user");
    let source = write(
        &project,
        ".agents/commands/triage.md",
        "Triage $1 for $2. Full request: $ARGUMENTS. Notes: @context.md. Again @context.md.",
    );
    write(&project, "context.md", "Only trusted project context.");
    let registry =
        CommandRegistry::discover(Some(&project), Some(&user), &SkillRegistry::default());
    let invocation = registry
        .parse("/triage \"login failure\" api original request")
        .unwrap()
        .unwrap();
    let expanded = registry.expand(&invocation, Some(&project)).unwrap();

    assert_eq!(
        expanded.original_message,
        "/triage \"login failure\" api original request"
    );
    assert_eq!(expanded.entry.source.as_deref(), Some(source.as_path()));
    assert!(
        expanded
            .instruction_layer
            .contains("Triage login failure for api.")
    );
    assert!(
        expanded
            .instruction_layer
            .contains("Full request: login failure api original request.")
    );
    assert!(
        expanded
            .instruction_layer
            .contains("Only trusted project context.")
    );
    assert_eq!(
        expanded
            .instruction_layer
            .matches("Only trusted project context.")
            .count(),
        2
    );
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
fn placeholder_expansion_is_single_pass_and_handles_multi_digit_positions() {
    let expanded = expand_arguments(
        "$1 $10 $ARGUMENTS $0",
        &(1..=10)
            .map(|value| format!("arg{value}"))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert_eq!(
        expanded,
        "arg1 arg10 arg1 arg2 arg3 arg4 arg5 arg6 arg7 arg8 arg9 arg10 $0"
    );

    let injected = expand_arguments("$1 then literal", &["$2".to_owned()]).unwrap();
    assert_eq!(injected, "$2 then literal");
}

#[test]
fn skill_shortcut_loads_its_body_from_the_shared_skill_registry() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skills");
    let project = fixtures.join("project");
    let user = fixtures.join("user");
    let skills = SkillRegistry::discover(Some(&project), Some(&user));
    let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);
    let invocation = registry
        .parse("/plan-small-task improve logs")
        .unwrap()
        .unwrap();
    assert_eq!(invocation.entry.kind, CommandKind::Skill);
    let expanded = registry.expand(&invocation, Some(&project)).unwrap();
    assert!(
        expanded
            .instruction_layer
            .contains("<hull-command name=\"/plan-small-task\"")
    );
    assert!(
        expanded
            .instruction_layer
            .contains("Given a task with a clear outcome")
    );
    assert_eq!(expanded.original_message, "/plan-small-task improve logs");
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

#[test]
fn command_body_horizontal_rule_is_not_malformed_frontmatter() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let command = write(
        &project,
        ".agents/commands/review.md",
        "Review these notes.\n---\nThen summarize them.\n",
    );
    let registry = CommandRegistry::discover(Some(&project), None, &SkillRegistry::default());

    assert!(
        registry
            .entries()
            .iter()
            .any(|entry| entry.name == "review")
    );
    assert!(
        registry
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.source != command)
    );
}
