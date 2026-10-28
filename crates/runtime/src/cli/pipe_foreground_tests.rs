use std::fs;

use crate::{Runtime, ShutdownMode, Store};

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
