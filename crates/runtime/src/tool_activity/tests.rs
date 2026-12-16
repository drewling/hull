#[test]
fn descriptions_are_fixed_and_unknown_names_are_redacted() {
    assert_eq!(
        super::description("project.list_active_work"),
        Some("Checking active work")
    );
    assert_eq!(
        super::description("project.list_retained_worktrees"),
        Some("Checking retained worktrees")
    );
    assert_eq!(
        super::description("project.read_file"),
        Some("Reading a file")
    );
    for name in [
        "",
        "mcp__private_server__private_tool",
        "project.read_file /private/secret",
        "project.read_file\nsecret",
    ] {
        assert_eq!(super::description(name), None);
    }
}
