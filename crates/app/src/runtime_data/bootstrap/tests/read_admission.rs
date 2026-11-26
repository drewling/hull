use super::*;

#[test]
fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(data.load_project(selection));
    assert!(loaded.result.is_ok());
    assert_eq!(loaded.selection, selection);

    let missing = ProjectSelection::new(ProjectId::new(), CommandId::new());
    let failed = block_on_without_tokio(data.load_project(missing));
    assert!(matches!(failed.result, Err(ProjectLoadError::Runtime(_))));
    assert_eq!(failed.selection, missing);

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn dropping_an_executor_read_cancels_the_task_before_shutdown() {
    struct NotifyDrop(std::sync::mpsc::Sender<()>);
    impl Drop for NotifyDrop {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
        }
    }
    let root = std::env::temp_dir().join(format!("hull-read-cancel-{}", Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone()).unwrap();
    let data = host.data();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (dropped_tx, dropped_rx) = std::sync::mpsc::channel();
    block_on_without_tokio(async {
        let mut read = Box::pin(data.run_on_executor(async move {
            let _drop = NotifyDrop(dropped_tx);
            started_tx.send(()).unwrap();
            std::future::pending::<Result<(), ProjectLoadError>>().await
        }));
        assert!(
            futures_util::future::poll_immediate(&mut read)
                .await
                .is_none()
        );
        started_rx.await.unwrap();
        drop(read);
    });
    dropped_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn app_runtime_starts_without_invalid_provider_routes_and_preserves_the_file() {
    let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).expect("app data directory exists");
    let route_path = root.join("provider-routes.json");
    fs::write(&route_path, b"not valid route config").expect("invalid provider routes are written");

    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("an invalid provider file does not prevent host startup");
    let data = host.data();
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::Unavailable {
            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert_eq!(fs::read(&route_path).unwrap(), b"not valid route config");

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("the database is closed before cleanup");
}

#[test]
fn shutdown_cancels_a_shared_token_until_every_operation_finishes() {
    let tracker = std::sync::Arc::new(super::super::read_admission::ReadTracker::new());
    let token = tokio_util::sync::CancellationToken::new();
    let first = tracker.begin_cancellable_operation(token.clone()).unwrap();
    let second = tracker.begin_cancellable_operation(token.clone()).unwrap();
    drop(first);
    block_on_without_tokio(async {
        let mut shutdown = Box::pin(tracker.close_and_drain());
        assert!(
            futures_util::future::poll_immediate(&mut shutdown)
                .await
                .is_none()
        );
        assert!(token.is_cancelled());
        drop(second);
        assert!(
            futures_util::future::poll_immediate(&mut shutdown)
                .await
                .is_some()
        );
    });
}

#[test]
fn a_freed_read_slot_reaches_the_load_waiting_behind_a_capacity_waiter() {
    let tracker = std::sync::Arc::new(super::super::read_admission::ReadTracker::new());
    let mut held: Vec<_> = (0..super::super::MAX_ACTIVE_READS)
        .map(|_| block_on_without_tokio(tracker.begin_when_available()).expect("tracker is open"))
        .collect();
    block_on_without_tokio(async {
        // The project loader waits for capacity first and reserves nothing; the model load queues behind it.
        let mut capacity = Box::pin(tracker.wait_for_capacity());
        let mut load = Box::pin(tracker.begin_when_available());
        assert!(
            futures_util::future::poll_immediate(&mut capacity)
                .await
                .is_none()
        );
        assert!(
            futures_util::future::poll_immediate(&mut load)
                .await
                .is_none()
        );
        drop(held.pop());
        assert_eq!(
            futures_util::future::poll_immediate(&mut capacity).await,
            Some(true)
        );
        assert!(
            futures_util::future::poll_immediate(&mut load)
                .await
                .is_some(),
            "the freed slot is still free, so the waiting load must not stay asleep"
        );
    });
}
