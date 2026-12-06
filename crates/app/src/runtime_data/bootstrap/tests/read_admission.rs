use super::*;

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
