use hull_core::{ContentHash, ProjectId};

use super::{McpSession, SessionKey, StdioServer};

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
    let key = SessionKey::new(project, "missing", ContentHash::sha256(b"revision"));

    let Err(error) = McpSession::connect_stdio(
        key,
        server,
        &[],
        None,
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
