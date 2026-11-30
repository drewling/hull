use super::safe_server_name;

#[test]
fn server_names_drop_control_and_bidi_characters() {
    assert_eq!(safe_server_name(Some("MCP\u{202e}\nserver")), "MCPserver");
}

#[test]
fn missing_or_blank_server_names_use_neutral_copy() {
    assert_eq!(safe_server_name(None), "Unnamed server");
    assert_eq!(safe_server_name(Some(" \u{200e} ")), "Unnamed server");
}
