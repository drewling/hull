use std::fs;

use super::*;
use crate::{ShutdownMode, tests::canonical_tempfile as tempfile};

#[test]
fn skill_unavailable_explains_disabled_and_invalid_definitions_without_leaking_content() {
    let project = tempfile::tempdir().expect("temporary project root");
    let user = tempfile::tempdir().expect("temporary user root");
    let disabled = project.path().join(".agents/skills/disabled");
    let invalid = project.path().join(".agents/skills/beta");
    fs::create_dir_all(&disabled).expect("create disabled skill");
    fs::create_dir_all(&invalid).expect("create invalid skill");
    fs::write(
        disabled.join("SKILL.md"),
        "---\nname: disabled\ndescription: Disabled skill.\ndisable-model-invocation: true\n---\nprivate disabled body",
    )
    .expect("write disabled skill");
    fs::write(
        invalid.join("SKILL.md"),
        "---\nname: beta\ndescription: [unclosed\n---\nprivate invalid body",
    )
    .expect("write invalid skill");

    let disabled = load(Some(project.path()), Some(user.path()), "disabled");
    let invalid = load(Some(project.path()), Some(user.path()), "beta");

    for outcome in [&disabled, &invalid] {
        let ToolOutcome::Error { code, message } = outcome else {
            panic!("expected a skill load error, got {outcome:?}");
        };
        assert_eq!(code, "skill_unavailable");
        assert!(!message.contains("private"));
        assert!(!message.contains("SKILL.md"));
    }
    let ToolOutcome::Error { message, .. } = disabled else {
        unreachable!();
    };
    assert!(message.contains("disabled for model invocation"));
    let ToolOutcome::Error { message, .. } = invalid else {
        unreachable!();
    };
    assert!(message.contains("invalid definition"));
}

#[tokio::test]
async fn cancelled_skill_worker_stays_accounted_until_shutdown_drain() {
    let root = tempfile::tempdir().expect("temporary runtime root");
    let runtime = crate::Runtime::new(
        crate::Store::open(root.path().join("store.sqlite")).expect("open test store"),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct runtime");
    let cancellation = CancellationToken::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let runtime_for_work = runtime.clone();
    let cancellation_for_dispatch = cancellation.clone();
    let dispatch_task = tokio::spawn(async move {
        dispatch(
            cancellation_for_dispatch,
            runtime_for_work.blocking_call(move || {
                let _test_result = started_tx.send(());
                release_rx
                    .blocking_recv()
                    .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
                Ok(ToolOutcome::Success {
                    content: Vec::new(),
                })
            }),
        )
        .await
    });

    started_rx.await.expect("blocking worker should start");
    cancellation.cancel();
    assert_eq!(
        dispatch_task.await.expect("dispatch should return"),
        ToolOutcome::Cancelled
    );
    assert_eq!(
        runtime.inner.store_workers.len(),
        1,
        "the blocking worker must stay tracked after its async waiter is cancelled"
    );

    let shutdown_runtime = runtime.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
    tokio::task::yield_now().await;
    assert!(
        !shutdown.is_finished(),
        "shutdown must wait for the tracked blocking worker"
    );
    let _test_result = release_tx.send(());
    shutdown
        .await
        .expect("shutdown task should finish")
        .expect("shutdown should drain");
}
