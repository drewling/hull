use super::*;

async fn cancel_test_run(runtime: &Runtime, run: RunId) {
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn public_cancel_persists_cancelled_run_and_unknown_usage() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StopObservedProvider {
            started: started.clone(),
            stream_dropped: stream_dropped.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
                    attempt,
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    owner: seat,
                    route: RouteId::from("scripted-route"),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("route.toml").unwrap(),
                        ContentHash::sha256(b"route"),
                    ),
                    messages: Vec::new(),
                    effort: None,
                    max_output_tokens: Some(16),
                })
                .await
        })
    };
    started.notified().await;
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *runtime
        .inner
        .cancel_after_provider_stop_hook
        .lock()
        .unwrap() = Some((reached_tx, release_rx));
    let first_cancel = {
        let runtime = runtime.clone();
        tokio::spawn(async move { cancel_test_run(&runtime, run).await })
    };
    reached_rx
        .await
        .expect("first Stop should pause after provider teardown");
    let generation_result = generation.await.unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "generation result: {generation_result:?}"
    );
    assert!(
        runtime.inner.active.lock().unwrap().contains_key(&run),
        "the active snapshot must remain available while a Stop caller is still returning"
    );
    cancel_test_run(&runtime, run).await;
    assert!(
        !first_cancel.is_finished(),
        "the first Stop should still be held at the controlled post-provider gate"
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_cancelled_event_order(&events.events, run, attempt);
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned {
                    run: event_run,
                    state: RunState::Cancelled,
                    ..
                } if event_run == run
            ))
            .count(),
        1,
        "overlapping Stop calls must persist one cancellation transition"
    );
    let shutdown_runtime = runtime.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
    while !runtime.inner.shutting_down.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    assert!(
        !shutdown.is_finished(),
        "Drain must wait while the first Stop caller is still returning"
    );
    release_tx
        .send(())
        .expect("first Stop should still own its release gate");
    first_cancel.await.unwrap();
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert!(
        !runtime.inner.active.lock().unwrap().contains_key(&run),
        "the active snapshot should be removed after the final Stop caller returns"
    );
    assert_eq!(shutdown.await.unwrap().unwrap().still_running, 0);
}
