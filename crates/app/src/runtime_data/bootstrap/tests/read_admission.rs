use super::*;

#[test]
fn shared_read_admission_is_bounded_under_concurrent_callers() {
    let tracker = Arc::new(ReadTracker::new());
    let guards = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ready = Arc::new(std::sync::Barrier::new(16));
    let mut threads = Vec::new();

    for _ in 0..16 {
        let tracker = tracker.clone();
        let guards = guards.clone();
        let ready = ready.clone();
        threads.push(thread::spawn(move || {
            ready.wait();
            if let ReadAdmission::Acquired(guard) = tracker.begin() {
                guards
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(guard);
            }
        }));
    }

    for thread in threads {
        thread.join().expect("admission worker completes");
    }
    let mut guards = guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guards.len(), MAX_ACTIVE_READS);
    assert_eq!(
        tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active,
        MAX_ACTIVE_READS
    );
    assert!(matches!(tracker.begin(), ReadAdmission::Busy));
    drop(guards.drain(..));
    assert_eq!(
        tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active,
        0
    );
}

#[test]
fn busy_read_keeps_the_original_selection_token() {
    let root = std::env::temp_dir().join(format!("hull-u2b-busy-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match data.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            _ => panic!("read slot should be available"),
        })
        .collect();
    let selection = ProjectSelection::new(data.project(), CommandId::new());

    let outcome = block_on_without_tokio(data.load_project(selection));
    assert_eq!(outcome.selection, selection);
    assert!(matches!(outcome.result, Err(ProjectLoadError::Busy)));

    drop(guards);
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn capacity_waiter_wakes_and_shutdown_closes_before_drain() {
    let tracker = Arc::new(ReadTracker::new());
    let mut guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            _ => panic!("read slot should be available"),
        })
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");

    runtime.block_on(async {
        let waiting_tracker = tracker.clone();
        let waiter = tokio::spawn(async move { waiting_tracker.wait_for_capacity().await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        drop(guards.pop());
        assert!(waiter.await.expect("capacity waiter completes"));

        let cancellation = CancellationToken::new();
        let guard = tracker
            .begin_cancellable_operation(cancellation.clone())
            .expect("host send is admitted before shutdown");
        let second_cancellation = CancellationToken::new();
        let second_guard = tracker
            .begin_cancellable_operation(second_cancellation.clone())
            .expect("second host send is admitted before shutdown");
        let closing_tracker = tracker.clone();
        let closer = tokio::spawn(async move { closing_tracker.close_and_drain().await });
        tokio::task::yield_now().await;
        assert!(matches!(tracker.begin(), ReadAdmission::Closed));
        assert!(cancellation.is_cancelled());
        assert!(second_cancellation.is_cancelled());
        assert!(
            tracker
                .begin_cancellable_operation(CancellationToken::new())
                .is_none()
        );
        assert!(!closer.is_finished());
        drop(guard);
        drop(second_guard);
        drop(guards);
        closer.await.expect("shutdown drain completes");
        assert!(
            tracker
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .cancellable
                .is_empty()
        );
    });
}

#[test]
fn host_admission_stays_open_until_stop_then_drains_before_wake_join() {
    let tracker = Arc::new(ReadTracker::new());
    let admission = tracker
        .begin_operation()
        .expect("host accepts operations after startup");
    drop(admission);
    let cancellation = CancellationToken::new();
    let guard = tracker
        .begin_cancellable_operation(cancellation.clone())
        .expect("host accepts a send before shutdown");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");

    runtime.block_on(async {
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let (wake_stop, wake_stop_rx) = tokio::sync::oneshot::channel();
        let (wake_started, wake_started_rx) = tokio::sync::oneshot::channel();
        let (wake_release, wake_release_rx) = tokio::sync::oneshot::channel();
        let wake_consumer = tokio::spawn(async move {
            let _ = wake_started.send(());
            let _ = wake_stop_rx.await;
            let _ = wake_release_rx.await;
        });
        wake_started_rx
            .await
            .expect("wake consumer starts after host startup");

        let closing_tracker = tracker.clone();
        let closer = tokio::spawn(async move {
            super::super::runtime_host::stop_host_and_drain(
                &closing_tracker,
                stop_rx,
                wake_stop,
                wake_consumer,
            )
            .await;
        });
        tokio::task::yield_now().await;
        assert!(
            !cancellation.is_cancelled(),
            "startup must not close the tracker or cancel active sends"
        );
        assert!(
            tracker.begin_operation().is_some(),
            "host remains available before stop"
        );
        stop.send(()).expect("host shutdown is requested");
        tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
            .await
            .expect("host shutdown cancels active sends after stop");
        drop(guard);
        assert!(
            tracker.begin_operation().is_none(),
            "host rejects new operations after shutdown starts"
        );
        tokio::task::yield_now().await;
        assert!(
            !closer.is_finished(),
            "shutdown drains sends before waiting for the wake consumer"
        );

        wake_release
            .send(())
            .expect("wake consumer is released by the test");
        closer
            .await
            .expect("host shutdown completes after consumer exits");
    });
}

#[test]
fn old_project_reads_are_stale_after_switch_and_reselect() {
    let mut selections = ProjectSelectionEpoch::default();
    let project = ProjectId::new();
    let first = selections.select(project);
    let other = selections.select(ProjectId::new());
    let second = selections.select(project);
    assert!(!selections.is_current(first));
    assert!(!selections.is_current(other));
    assert!(selections.is_current(second));
}

#[test]
fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(data.load_project(selection));
    assert!(loaded.result.is_ok());
    assert_eq!(loaded.selection, selection);

    let missing = ProjectSelection::new(ProjectId::new(), CommandId::new());
    let failed = block_on_without_tokio(data.load_project(missing));
    assert!(matches!(failed.result, Err(ProjectLoadError::Runtime(_))));

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn app_runtime_does_not_start_with_invalid_provider_routes() {
    let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).expect("app data directory exists");
    fs::write(root.join("provider-routes.json"), b"not valid route config")
        .expect("invalid provider routes are written");

    let Err(error) = RuntimeHost::start_at(root.clone()) else {
        panic!("invalid routes must prevent Runtime startup");
    };
    assert_eq!(error, "Provider route configuration could not be loaded");

    fs::remove_dir_all(root).expect("failed Runtime startup released the database");
}
