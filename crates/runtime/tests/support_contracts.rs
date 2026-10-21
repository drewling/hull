mod support;

use std::io::Cursor;
use std::time::Duration;

use support::fake_clock::FakeClock;
use support::fake_provider::{FakeProvider, ProviderDelta, ProviderStep};
use support::fake_stdio_mcp::FakeStdioMcpServer;

#[test]
fn fake_provider_replays_streams_rate_limits_outages_and_hang_scenarios() {
    let stream = vec![
        ProviderDelta::Text("partial".to_owned()),
        ProviderDelta::ToolCallFragment("{}".to_owned()),
        ProviderDelta::Complete,
    ];
    let mut provider = FakeProvider::new([
        ProviderStep::Stream(stream.clone()),
        ProviderStep::HttpStatus {
            status: 429,
            retry_after: Some(Duration::from_secs(2)),
        },
        ProviderStep::HttpStatus {
            status: 503,
            retry_after: None,
        },
        ProviderStep::Hang,
    ]);

    assert_eq!(provider.next_step(), Some(ProviderStep::Stream(stream)));
    assert_eq!(
        provider.next_step(),
        Some(ProviderStep::HttpStatus {
            status: 429,
            retry_after: Some(Duration::from_secs(2)),
        })
    );
    assert_eq!(
        provider.next_step(),
        Some(ProviderStep::HttpStatus {
            status: 503,
            retry_after: None,
        })
    );
    assert_eq!(provider.next_step(), Some(ProviderStep::Hang));
    assert_eq!(provider.next_step(), None);
}

#[test]
fn fake_clock_advances_without_wall_clock_sleep() {
    let clock = FakeClock::at(Duration::from_secs(10));
    assert_eq!(clock.now(), Duration::from_secs(10));
    assert_eq!(
        clock.advance(Duration::from_secs(5)),
        Duration::from_secs(15)
    );
    assert_eq!(clock.now(), Duration::from_secs(15));
}

#[test]
fn fake_stdio_mcp_server_serves_scripted_json_rpc_lines() {
    let mut server = FakeStdioMcpServer::new([
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26"}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#.to_owned(),
    ]);
    let requests = Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":1}\n{\"jsonrpc\":\"2.0\",\"id\":2}\n");
    let mut responses = Vec::new();

    assert_eq!(
        server
            .serve(requests, &mut responses)
            .expect("serve fixture"),
        2
    );
    assert_eq!(
        String::from_utf8(responses).expect("fixture responses are UTF-8"),
        concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-03-26\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}\n"
        )
    );
}

#[cfg(unix)]
#[test]
fn kill_harness_waits_for_checkpoint_marker_and_kills_only_its_child() {
    use std::process::Command;

    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("printf 'checkpoint-ready\\n'; exec /bin/sleep 30");
    let mut child =
        support::kill_harness::KillHarness::spawn(&mut command).expect("spawn isolated child");

    assert_eq!(
        child
            .wait_for_output("checkpoint-ready", Duration::from_secs(2))
            .expect("receive checkpoint marker"),
        "checkpoint-ready"
    );
    assert!(
        !child
            .kill9_and_wait()
            .expect("kill and wait for owned child")
            .success()
    );
}
