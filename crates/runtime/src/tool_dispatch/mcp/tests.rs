use super::cause_summary;

#[test]
fn mcp_failure_cause_is_withheld() {
    let summary = cause_summary(Some(
        "error sending request for url (https://user:pass@server.example/mcp?apiKey=abc123): connection refused",
    ));

    assert_eq!(summary, "the server refused the connection");
    assert_eq!(
        cause_summary(Some("connection refused by peer")),
        "the server refused the connection"
    );
    assert_eq!(
        cause_summary(Some("request timed out")),
        "the server did not respond in time"
    );
    assert_eq!(cause_summary(None), "the cause is unknown");
}
