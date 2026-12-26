use super::{load_host_mcp_servers, validate_host_mcp_import};
use crate::McpTransportConfig;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn entries_from_claude_code_and_codex_load_or_say_why_not() {
    let directory = tempfile::tempdir().unwrap();
    let entries = [
        ("untyped-url", json!({"url":"https://mcp.example.test/a"})),
        ("streamable", json!({"type":"streamable-http", "url":"${BASE:-https://mcp.example.test}/b", "headers":{"Authorization":"Bearer ${TOKEN}"}})),
        ("no-cwd", json!({"command":"${TOKEN}-server", "args":["${EMPTY:-unused}"]})),
        ("cwd", json!({"command":"server", "cwd":directory.path()})),
        ("sse", json!({"type":"sse", "url":"https://mcp.example.test/sse"})),
        ("unset", json!({"url":"https://mcp.example.test/${HOME}"})),
    ]
    .map(|(name, value)| (name.to_owned(), value));
    // `HOME` is set in this process: only the given shell variables are read.
    let shell =
        [("TOKEN", "shell-token"), ("EMPTY", "")].map(|(key, value)| (key.into(), value.into()));

    let (registrations, failures) = load_host_mcp_servers(BTreeMap::from(entries.clone()), &shell);

    let server = |name: &str| {
        &registrations
            .iter()
            .find(|registration| registration.key.server() == name)
            .unwrap()
            .transport
    };
    assert!(matches!(
        server("untyped-url"),
        McpTransportConfig::StreamableHttp { .. }
    ));
    assert!(matches!(
        server("streamable"),
        McpTransportConfig::StreamableHttp { endpoint, .. } if endpoint == "https://mcp.example.test/b"
    ));
    assert!(matches!(
        server("no-cwd"),
        McpTransportConfig::Stdio(stdio)
            if stdio.program.as_os_str() == "shell-token-server"
                && stdio.arguments == [""]
                && Some(&stdio.working_directory) == std::env::home_dir().as_ref()
    ));
    assert_eq!(registrations.len(), 4);
    let reasons = failures
        .iter()
        .map(|failure| (failure.server.as_str(), failure.reason.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert!(reasons["sse"].contains("SSE"));
    assert!(reasons["unset"].contains("${HOME}"));
    assert!(!format!("{failures:?}").contains("shell-token"));
    // Saving does not need the variable to be set yet.
    assert!(validate_host_mcp_import("unset", &entries[5].1));
    assert!(!validate_host_mcp_import("sse", &entries[4].1));
}
