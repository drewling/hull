use super::cause_summary;

#[test]
fn mcp_failure_cause_hides_credentials_in_urls() {
    let summary = cause_summary(Some(
        "error sending request for url (https://user:pass@server.example/mcp?apiKey=abc123): connection refused",
    ));

    assert_eq!(
        summary,
        "cause: error sending request for url [url] connection refused"
    );
    assert_eq!(cause_summary(None), "the cause is unknown");
}
