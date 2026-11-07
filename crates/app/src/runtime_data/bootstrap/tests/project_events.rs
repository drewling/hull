use super::*;

#[test]
fn project_event_executor_bridge_waits_and_retries_without_tokio_context() {
    let fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let data = fixture.data.clone();
    let runtime = fixture.runtime.clone();
    let handle = fixture.executor.handle().clone();
    let project = fixture.project;
    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        handle.block_on(runtime.submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project,
            name: "Updated from Runtime".into(),
        }))
    });

    let (mut subscription, page) =
        block_on_without_tokio(data.next_project_event_page(subscription))
            .expect("idle event page wait completes on the Runtime executor");
    writer
        .join()
        .expect("Runtime event writer thread joins")
        .expect("Runtime project rename succeeds");
    assert_eq!(page.events.len(), 1);
    assert!(subscription.acknowledge(page.next_cursor));
    block_on_without_tokio(data.wait_for_project_event_retry())
        .expect("retry delay completes without a Tokio context on the caller");

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn unacknowledged_project_event_replays_from_last_ack_after_reconnect() {
    let fixture = ComposerStartFixture::new();
    let last_ack = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(last_ack).unwrap();
    fixture
        .executor
        .block_on(fixture.runtime.submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project: fixture.project,
            name: "Changed while consumer is disconnected".into(),
        }))
        .unwrap();

    let (unacked_subscription, first_page) =
        block_on_without_tokio(fixture.data.next_project_event_page(subscription))
            .expect("event page arrives through the Runtime executor bridge");
    assert_eq!(first_page.events.len(), 1);
    let delivered_cursor = first_page.next_cursor;
    drop(unacked_subscription);

    // The consumer saves its reconnect cursor only after apply and acknowledge. Simulate a
    // disconnect after delivery but before ack, then resume from that exact prior cursor.
    let subscription = fixture.data.subscribe_project_events(last_ack).unwrap();
    let (mut reconnected, replayed_page) =
        block_on_without_tokio(fixture.data.next_project_event_page(subscription))
            .expect("the unacknowledged page replays from the last saved cursor");
    assert_eq!(replayed_page.next_cursor, delivered_cursor);
    assert_eq!(replayed_page.events.len(), 1);
    assert!(reconnected.acknowledge(replayed_page.next_cursor));

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn dropping_project_event_wait_releases_runtime_read_admission() {
    let mut fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let (wait_started, waiting) = std::sync::mpsc::channel();
    fixture.data.signal_event_page_wait_for_test(wait_started);
    {
        let mut wait = Box::pin(fixture.data.next_project_event_page(subscription));
        let mut context = Context::from_waker(Waker::noop());
        assert!(matches!(wait.as_mut().poll(&mut context), Poll::Pending));
        waiting
            .recv_timeout(Duration::from_secs(2))
            .expect("Runtime worker reached the caught-up page wait before cancellation");
    }

    fixture
        .executor
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                fixture.data.tracker.close_and_drain(),
            )
            .await
        })
        .expect("dropping the GPUI-side wait cancels its Runtime worker and releases admission");
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn idle_project_event_wait_leaves_foreground_read_capacity_available() {
    let mut fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let (wait_started, waiting) = std::sync::mpsc::channel();
    fixture.data.signal_event_page_wait_for_test(wait_started);
    let mut wait = Box::pin(fixture.data.next_project_event_page(subscription));
    let mut context = Context::from_waker(Waker::noop());
    assert!(matches!(wait.as_mut().poll(&mut context), Poll::Pending));
    waiting
        .recv_timeout(Duration::from_secs(2))
        .expect("Runtime worker is parked in next_page at the caught-up cursor");

    let selection = ProjectSelection::new(fixture.project, CommandId::new());
    let outcome = block_on_without_tokio(fixture.data.load_project_home(selection));
    assert_eq!(outcome.selection, selection);
    assert!(!matches!(outcome.seat_view, Err(ProjectLoadError::Busy)));

    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match fixture.data.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => panic!("idle event wait must not consume loader capacity"),
            ReadAdmission::Closed => panic!("fixture Runtime is accepting reads"),
        })
        .collect();
    assert!(matches!(fixture.data.tracker.begin(), ReadAdmission::Busy));
    drop(guards);
    drop(wait);

    fixture
        .executor
        .block_on(async { fixture.data.tracker.close_and_drain().await });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
