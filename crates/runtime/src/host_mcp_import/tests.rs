use super::*;

#[test]
fn project_import_reads_bounded_source_without_following_symlinks() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let root = BoundProjectRoot::open(directory.path().canonicalize().unwrap()).unwrap();
    assert!(read_project_mcp_import(&root).unwrap().1.is_empty());
    let bytes = br#"{"mcpServers":{"fixture":{"command":"server"}}}"#;
    std::fs::write(directory.path().join(".mcp.json"), bytes).unwrap();
    let (read, servers) = read_project_mcp_import(&root).unwrap();
    assert_eq!(read, bytes);
    assert_eq!(servers.len(), 1);
    std::fs::remove_file(directory.path().join(".mcp.json")).unwrap();
    symlink("elsewhere", directory.path().join(".mcp.json")).unwrap();
    assert!(read_project_mcp_import(&root).is_err());
}

#[test]
fn import_preserves_project_cwd_and_requires_explicit_conflict_resolution() {
    let directory = tempfile::tempdir().unwrap();
    let root = BoundProjectRoot::open(directory.path().canonicalize().unwrap()).unwrap();
    let source = BTreeMap::from([("server".to_owned(), serde_json::json!({"command":"server"}))]);
    let registry = BTreeMap::from([("server".to_owned(), serde_json::json!({"command":"other"}))]);
    let decision = HostMcpImportDecision {
        source_name: "server".to_owned(),
        action: HostMcpImportAction::Import,
    };
    assert!(project_import_changes(&root, &source, &registry, &[decision], |_, _| true).is_err());
    let decision = HostMcpImportDecision {
        source_name: "server".to_owned(),
        action: HostMcpImportAction::Replace,
    };
    let changes =
        project_import_changes(&root, &source, &registry, &[decision], |_, _| true).unwrap();
    let (expected, replacement) = changes.get("server").unwrap();
    assert_eq!(expected.as_ref(), registry.get("server"));
    assert_eq!(
        replacement.as_ref().unwrap()["cwd"],
        root.path().to_str().unwrap()
    );
}
