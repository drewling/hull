use crate::{Runtime, ShutdownMode, Store};

#[tokio::test]
async fn missing_host_route_keeps_work_unstarted() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).expect("open test Store"),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime");

    let route = super::configured_work_route(&runtime, directory.path())
        .await
        .expect("missing provider route is valid");
    assert!(route.is_none(), "work should remain queued without a route");

    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers");
}
