use super::*;

#[test]
fn batch_conflict_preserves_registry_and_unknown_fields() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("mcp.json");
    let first = serde_json::json!({"type":"http","url":"https://example.test","headers":{"Authorization":"secret"},"enabled":false});
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "other": {"kept": true}, "mcpServers": {"first": first}
        }))
        .unwrap(),
    )
    .unwrap();
    let original = fs::read(&path).unwrap();
    let changes = BTreeMap::from([
        (
            "first".to_owned(),
            (Some(serde_json::json!({"stale": true})), None),
        ),
        (
            "second".to_owned(),
            (
                None,
                Some(serde_json::json!({"command": "server", "enabled": false})),
            ),
        ),
    ]);
    let expected = read_host_mcp_registry(root.path()).unwrap();
    let error = apply_host_mcp_changes(root.path(), &changes, &expected, || Ok(())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(!error.to_string().contains("secret"));
    assert_eq!(fs::read(&path).unwrap(), original);

    let changes = BTreeMap::from([(
        "second".to_owned(),
        (
            None,
            Some(serde_json::json!({"command": "server", "enabled": false})),
        ),
    )]);
    apply_host_mcp_changes(root.path(), &changes, &expected, || Ok(())).unwrap();
    let document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["other"]["kept"], true);
    assert_eq!(document["mcpServers"]["first"], first);
    assert_eq!(read_host_mcp_registry(root.path()).unwrap().len(), 2);
    let updated = fs::read(&path).unwrap();
    let stale = BTreeMap::from([("third".to_owned(), (None, Some(serde_json::json!({}))))]);
    assert_eq!(
        apply_host_mcp_changes(root.path(), &stale, &expected, || Ok(()))
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&path).unwrap(), updated);
    let current = read_host_mcp_registry(root.path()).unwrap();
    assert!(
        apply_host_mcp_changes(root.path(), &stale, &current, || {
            Err(io::Error::new(io::ErrorKind::InvalidData, "source changed"))
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), updated);
}

#[test]
fn invalid_registry_is_not_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("mcp.json");
    fs::write(&path, b"{secret invalid").unwrap();
    let changes = BTreeMap::from([("server".to_owned(), (None, Some(serde_json::json!({}))))]);
    let error =
        apply_host_mcp_changes(root.path(), &changes, &BTreeMap::new(), || Ok(())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(!error.to_string().contains("secret"));
    assert_eq!(fs::read(&path).unwrap(), b"{secret invalid");
}
