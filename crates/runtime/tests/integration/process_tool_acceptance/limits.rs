use super::*;

/// The executable and arguments are fixed, input arrives on stdin and `HOME` comes from the
/// login shell snapshot rather than Hull's own environment.
#[tokio::test]
async fn public_runtime_process_uses_fixed_executable_stdin_and_startup_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let expected_home = root.path().to_string_lossy().into_owned();
    let project = ProjectId::new();
    let input = "plain stdin; not a command";
    let script = vec!["-c".into(), "printf '%s|' \"$HOME\"; /bin/cat".into()];
    let timeout = Duration::from_secs(3);
    let h = Box::pin(harness(root, project, "/bin/sh", script, timeout, input)).await;
    generate_command(&h, RunId::new()).await.unwrap();
    assert_eq!(h.provider.request_count(), 2);
    let observed = observed_result(&h);
    assert!(
        matches!(&observed, Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text }
                if text.contains(&expected_home) && text.contains(input)
        ))),
        "{observed:?}"
    );
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}
