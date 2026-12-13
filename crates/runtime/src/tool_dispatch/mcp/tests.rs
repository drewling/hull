use super::cause_summary;
use hull_mcp::FailureCause;

#[test]
fn failure_wording_names_the_kind_and_never_server_text() {
    assert_eq!(cause_summary(None), "the cause is unknown");
    assert_eq!(
        cause_summary(Some(FailureCause::ServerError(-32602))),
        "the server answered with error code -32602"
    );
    assert_eq!(
        cause_summary(Some(FailureCause::TimedOut)),
        "the server did not respond in time"
    );
}
