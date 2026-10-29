use std::{collections::HashMap, fs};

use crate::{Runtime, ShutdownMode, Store};
use hull_core::WakeId;
use tokio::time::{Duration, Instant};

#[tokio::test]
async fn foreground_wake_backoff_skips_only_claimed_work_and_does_not_block_shutdown() {
    let now = Instant::now();
    let claimed_wake = WakeId::new();
    let other_wake = WakeId::new();
    let retry_after = HashMap::from([(claimed_wake, now + Duration::from_secs(30))]);

    let due_wakes = [claimed_wake, other_wake];
    let dispatchable: Vec<_> = due_wakes
        .into_iter()
        .filter(|wake| !super::pipe::wake_is_in_retry_backoff(&retry_after, *wake, now))
        .collect();
    assert_eq!(dispatchable, [other_wake]);

    let keep_running =
        super::pipe::wait_for_foreground_tick_or_shutdown(std::future::ready(Ok(())))
            .await
            .expect("shutdown signal is handled");
    assert!(
        !keep_running,
        "shutdown wins without waiting for wake cooldown"
    );
}

#[tokio::test]
async fn foreground_route_load_failure_is_reported_before_startup_reconciliation() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    fs::write(directory.path().join("provider-routes.json"), "{")
        .expect("write malformed route configuration");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).expect("open test Store"),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime");

    let error = crate::cli::run_foreground(
        &runtime,
        hull_core::ProjectId::new(),
        directory.path(),
        None,
    )
    .await
    .expect_err("malformed host routes must fail before lifecycle startup");
    assert!(error.to_string().starts_with("load host provider routes:"));

    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers after startup failure");
}
