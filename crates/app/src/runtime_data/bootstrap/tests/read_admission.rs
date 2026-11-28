use super::*;

#[test]
fn project_snapshot_waits_for_read_capacity_outside_tokio() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(async {
        let mut held: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("read slot is available"),
            })
            .collect();
        let mut load = Box::pin(data.load_project(selection));
        assert!(
            futures_util::future::poll_immediate(&mut load)
                .await
                .is_none()
        );
        drop(held.pop());
        load.await
    });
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
fn routine_list_waits_for_foreground_read_capacity() {
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(async {
        let mut held: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("read slot is available"),
            })
            .collect();
        let page = data.load_routines(selection, CommandId::new(), 50).await;
        assert!(matches!(page.result, Err(ProjectLoadError::Busy)));
        let mut abandoned = Box::pin(data.load_routines(selection, CommandId::new(), 0));
        assert!(
            futures_util::future::poll_immediate(&mut abandoned)
                .await
                .is_none()
        );
        drop(abandoned);
        let mut load = Box::pin(data.load_routines(selection, CommandId::new(), 0));
        assert!(
            futures_util::future::poll_immediate(&mut load)
                .await
                .is_none(),
            "list should wait rather than report Busy"
        );
        drop(held.pop());
        load.await
    });
    assert!(loaded.result.is_ok());
    drop(data);
    host.shutdown_and_join();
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
    let tracker = std::sync::Arc::new(hull_runtime::ReadTracker::new());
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
