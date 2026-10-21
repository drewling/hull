mod support;

use std::io::Cursor;
use std::time::Duration;

use support::fake_clock::FakeClock;
use support::fake_provider::{FakeProvider, ProviderDelta, ProviderStep};
use support::fake_stdio_mcp::FakeStdioMcpServer;

#[test]
fn crash_window_fixture_covers_each_effect_boundary_with_stable_markers() {
    use support::crash_windows::CrashWindow;

    assert_eq!(CrashWindow::ALL.len(), 4);
    let markers = CrashWindow::ALL.map(CrashWindow::marker);
    assert_eq!(
        markers,
        [
            "hull-checkpoint:before-effect-intent",
            "hull-checkpoint:after-intent-before-dispatch",
            "hull-checkpoint:after-dispatch-before-receipt",
            "hull-checkpoint:after-receipt",
        ]
    );
}

#[test]
fn crash_checkpoint_binds_task_run_attempt_and_effect_ids() {
    use hull_core::{AttemptId, EffectId, RunId, TaskId};
    use support::crash_windows::{CrashCheckpoint, CrashWindow};

    let checkpoint = CrashCheckpoint {
        window: CrashWindow::AfterDispatchBeforeReceipt,
        task_id: TaskId::new(),
        run_id: RunId::new(),
        attempt_id: AttemptId::new(),
        effect_id: EffectId::new(),
    };

    assert_eq!(checkpoint.window, CrashWindow::AfterDispatchBeforeReceipt);
    let marker = checkpoint.marker();
    assert!(marker.starts_with("hull-checkpoint:after-dispatch-before-receipt "));
    assert!(marker.contains(&format!("task={}", checkpoint.task_id)));
    assert!(marker.contains(&format!("run={}", checkpoint.run_id)));
    assert!(marker.contains(&format!("attempt={}", checkpoint.attempt_id)));
    assert!(marker.contains(&format!("effect={}", checkpoint.effect_id)));
}

#[cfg(unix)]
#[test]
fn kill_harness_accepts_each_typed_crash_checkpoint_marker() {
    use hull_core::{AttemptId, EffectId, RunId, TaskId};
    use std::process::Command;
    use support::crash_windows::{CrashCheckpoint, CrashWindow};
    use support::kill_harness::KillHarness;

    for window in CrashWindow::ALL {
        let checkpoint = CrashCheckpoint {
            window,
            task_id: TaskId::new(),
            run_id: RunId::new(),
            attempt_id: AttemptId::new(),
            effect_id: EffectId::new(),
        };
        let expected = checkpoint.marker();
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("printf '%s\\n' \"$1\"; exec /bin/sleep 30")
            .arg("hull-checkpoint-fixture")
            .arg(&expected);
        let mut child = KillHarness::spawn(&mut command).expect("spawn isolated checkpoint child");

        assert_eq!(
            child
                .wait_for_output(&expected, Duration::from_secs(2))
                .expect("receive typed checkpoint marker"),
            expected
        );
        assert!(
            !child
                .kill9_and_wait()
                .expect("kill and wait for owned checkpoint child")
                .success()
        );
    }
}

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
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2026-07-28"}}"#.to_owned(),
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
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2026-07-28\"}}\n",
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
