use std::{ffi::OsString, fs, path::Path};

use hull_core::{ContentHash, ProjectId};

use super::{McpSession, SessionKey, StdioServer, TransportIdentity};

fn hash(label: &str) -> ContentHash {
    ContentHash::sha256(label.as_bytes())
}

fn make_key(
    project: ProjectId,
    root: &Path,
    endpoint: TransportIdentity,
    credential_reference: &str,
    credential_revision: &str,
    authorization_context: &str,
) -> SessionKey {
    SessionKey::new(
        project,
        root,
        endpoint,
        hash(credential_reference),
        hash(credential_revision),
        hash(authorization_context),
    )
    .unwrap()
}

#[test]
fn sessions_are_isolated_by_project_root_endpoint_credentials_and_authorization() {
    let root = std::env::temp_dir().join(format!("hull-mcp-root-{}", ProjectId::new()));
    let other_root = root.with_extension("other");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&other_root).unwrap();
    let project = ProjectId::new();
    let endpoint = TransportIdentity::streamable_http("https://mcp.example/a");
    let base = make_key(
        project,
        &root,
        endpoint.clone(),
        "credential-ref-a",
        "credential-revision-1",
        "authorization-a",
    );

    assert_ne!(
        base,
        make_key(
            ProjectId::new(),
            &root,
            endpoint.clone(),
            "credential-ref-a",
            "credential-revision-1",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &other_root,
            endpoint.clone(),
            "credential-ref-a",
            "credential-revision-1",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &root,
            TransportIdentity::streamable_http("https://mcp.example/b"),
            "credential-ref-a",
            "credential-revision-1",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &root,
            TransportIdentity::stdio(&StdioServer {
                program: "fixture".into(),
                arguments: Vec::new(),
                working_directory: root.clone(),
                environment: Vec::new(),
            }),
            "credential-ref-a",
            "credential-revision-1",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &root,
            endpoint.clone(),
            "credential-ref-b",
            "credential-revision-1",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &root,
            endpoint.clone(),
            "credential-ref-a",
            "credential-revision-2",
            "authorization-a",
        )
    );
    assert_ne!(
        base,
        make_key(
            project,
            &root,
            endpoint,
            "credential-ref-a",
            "credential-revision-1",
            "authorization-b",
        )
    );

    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(other_root).unwrap();
}

#[test]
fn session_key_debug_does_not_expose_endpoint_or_auth_identifiers() {
    let root = std::env::temp_dir();
    let endpoint_marker = "https://user:password@example.test/mcp?token=secret";
    let marker = "do-not-log-this-profile-id";
    let key = make_key(
        ProjectId::new(),
        &root,
        TransportIdentity::streamable_http(endpoint_marker),
        marker,
        "credential-revision-secret",
        "authorization-context-secret",
    );

    let debug = format!("{key:?}");
    assert!(!debug.contains(endpoint_marker));
    assert!(!debug.contains("password"));
    assert!(!debug.contains("token=secret"));
    assert!(!debug.contains(marker));
    assert!(!debug.contains("credential-revision-secret"));
    assert!(!debug.contains("authorization-context-secret"));
}

#[tokio::test]
async fn stdio_start_failure_keeps_its_source_without_exposing_process_details() {
    use std::error::Error as _;

    let root = std::env::temp_dir();
    let project = ProjectId::new();
    let server = StdioServer {
        program: root.join(format!("missing-mcp-server-{}", ProjectId::new())),
        arguments: Vec::new(),
        working_directory: root.clone(),
        environment: Vec::new(),
    };
    let key = make_key(
        project,
        &root,
        TransportIdentity::stdio(&server),
        "credential-ref",
        "credential-revision",
        "authorization-context",
    );

    let Err(error) = McpSession::connect_stdio(
        key,
        server,
        Vec::new(),
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    else {
        panic!("the fixture executable does not exist");
    };

    assert_eq!(
        error.to_string(),
        "MCP connection failed: MCP stdio server failed to start"
    );
    let source = error.source().expect("the typed source is retained");
    assert!(
        source
            .source()
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .is_some()
    );
    let diagnostic = format!("{error:?}");
    assert!(diagnostic.contains("[REDACTED]"));
    assert!(!diagnostic.contains("missing-mcp-server-"));
}

#[test]
fn stdio_identity_includes_process_configuration_without_debug_leaks() {
    let server = StdioServer {
        program: "python3".into(),
        arguments: vec![OsString::from("server.py")],
        working_directory: "/tmp/project".into(),
        environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("secret"))],
    };
    let same = StdioServer {
        program: "python3".into(),
        arguments: vec![OsString::from("server.py")],
        working_directory: "/tmp/project".into(),
        environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("secret"))],
    };
    let changed = StdioServer {
        environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("other"))],
        program: same.program.clone(),
        arguments: same.arguments.clone(),
        working_directory: same.working_directory.clone(),
    };
    assert_eq!(
        TransportIdentity::stdio(&server),
        TransportIdentity::stdio(&same)
    );
    assert_ne!(
        TransportIdentity::stdio(&server),
        TransportIdentity::stdio(&changed)
    );
    assert!(!format!("{:?}", TransportIdentity::stdio(&server)).contains("secret"));
}
